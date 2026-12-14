use std::time::Instant;

use chrono::Utc;
use recette_browser::{BrowserDriver, HostFactsAccumulator, PageSnapshot};
use recette_core::{RunnerEvent, StepTrace};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::OrchestratorError;
use crate::llm::{LlmClient, LlmMessage, LlmRequest, ToolCall, ToolSpec};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ExecutorOutcome {
    Completed { summary: String },
    PausedForHuman { reason: String },
    Stalled { reason: String },
    BudgetExhausted { max_steps: usize },
    Failed { reason: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioExecutionResult {
    pub scenario_code: String,
    pub outcome: ExecutorOutcome,
    pub traces: Vec<StepTrace>,
    pub screenshots: Vec<String>,
}

pub fn browser_tool_specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "navigate".to_string(),
            description: "Navigate browser to an absolute URL.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": { "url": { "type": "string" } },
                "required": ["url"]
            }),
        },
        ToolSpec {
            name: "snapshot".to_string(),
            description: "Capture the current interactive element tree and alerts.".to_string(),
            parameters: json!({ "type": "object", "properties": {} }),
        },
        ToolSpec {
            name: "click".to_string(),
            description: "Click an interactive element by index (e.g. '0') or selector/label."
                .to_string(),
            parameters: json!({
                "type": "object",
                "properties": { "target": { "type": "string" } },
                "required": ["target"]
            }),
        },
        ToolSpec {
            name: "fill".to_string(),
            description: "Fill an input field identified by target with a value.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string" },
                    "value": { "type": "string" }
                },
                "required": ["target", "value"]
            }),
        },
        ToolSpec {
            name: "select".to_string(),
            description: "Select an option in a dropdown identified by target.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string" },
                    "option": { "type": "string" }
                },
                "required": ["target", "option"]
            }),
        },
        ToolSpec {
            name: "press".to_string(),
            description: "Press a keyboard key (e.g. 'Enter', 'Tab', 'Escape').".to_string(),
            parameters: json!({
                "type": "object",
                "properties": { "key": { "type": "string" } },
                "required": ["key"]
            }),
        },
        ToolSpec {
            name: "wait_for".to_string(),
            description: "Wait for a condition such as networkidle, text, or selector.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": { "condition": { "type": "string" } },
                "required": ["condition"]
            }),
        },
        ToolSpec {
            name: "reload".to_string(),
            description: "Reload the current page.".to_string(),
            parameters: json!({ "type": "object", "properties": {} }),
        },
        ToolSpec {
            name: "screenshot".to_string(),
            description: "Capture a labeled PNG screenshot into the run evidence directory."
                .to_string(),
            parameters: json!({
                "type": "object",
                "properties": { "label": { "type": "string" } },
                "required": ["label"]
            }),
        },
        ToolSpec {
            name: "complete_scenario".to_string(),
            description: "Finish the scenario once the objective is verified.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": { "summary": { "type": "string" } },
                "required": ["summary"]
            }),
        },
        ToolSpec {
            name: "request_human_intervention".to_string(),
            description: "Pause execution when CAPTCHA, 2FA/OTP, or manual approval is required."
                .to_string(),
            parameters: json!({
                "type": "object",
                "properties": { "reason": { "type": "string" } },
                "required": ["reason"]
            }),
        },
    ]
}

const HUMAN_GATE_MARKERS: [&str; 7] = [
    "captcha",
    "recaptcha",
    "hcaptcha",
    "verify you are human",
    "two-factor",
    "2fa",
    "one-time password",
];

pub fn detect_human_gate(snapshot: &PageSnapshot) -> Option<String> {
    let mut candidates: Vec<&str> = Vec::new();
    candidates.push(snapshot.title.as_str());
    if let Some(modal) = &snapshot.active_modal {
        candidates.push(modal.as_str());
    }
    for alert in &snapshot.alerts {
        candidates.push(alert.as_str());
    }
    for el in &snapshot.elements {
        candidates.push(el.label.as_str());
        if let Some(name) = &el.name {
            candidates.push(name.as_str());
        }
    }

    for text in candidates {
        let lower = text.to_ascii_lowercase();
        for marker in HUMAN_GATE_MARKERS {
            if lower.contains(marker) {
                return Some(format!(
                    "Detected human verification gate ({marker}) on '{}'",
                    snapshot.url
                ));
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct Executor {
    pub max_steps: usize,
    pub stall_threshold: usize,
}

impl Default for Executor {
    fn default() -> Self {
        Self {
            max_steps: 25,
            stall_threshold: 3,
        }
    }
}

impl Executor {
    pub fn new(max_steps: usize, stall_threshold: usize) -> Self {
        Self {
            max_steps: max_steps.max(1),
            stall_threshold: stall_threshold.max(2),
        }
    }

    pub async fn run_scenario(
        &self,
        run_id: Uuid,
        scenario_code: &str,
        objective: &str,
        driver: &mut dyn BrowserDriver,
        client: &dyn LlmClient,
        event_tx: &mpsc::Sender<RunnerEvent>,
    ) -> Result<ScenarioExecutionResult, OrchestratorError> {
        let mut current_snapshot = driver.snapshot()?;
        let mut traces: Vec<StepTrace> = Vec::new();
        let mut screenshots: Vec<String> = Vec::new();
        let mut last_signature: Option<(String, Option<String>, Option<String>)> = None;
        let mut repeat_count: usize = 0;

        let tools = browser_tool_specs();

        for step_idx in 0..self.max_steps {
            if let Some(reason) = detect_human_gate(&current_snapshot) {
                let _ = event_tx
                    .send(RunnerEvent::HumanInterventionRequired {
                        run_id,
                        scenario_code: scenario_code.to_string(),
                        reason: reason.clone(),
                    })
                    .await;
                return Ok(ScenarioExecutionResult {
                    scenario_code: scenario_code.to_string(),
                    outcome: ExecutorOutcome::PausedForHuman { reason },
                    traces,
                    screenshots,
                });
            }

            let prompt_payload = json!({
                "scenario_code": scenario_code,
                "objective": objective,
                "step_index": step_idx,
                "max_steps": self.max_steps,
                "snapshot": current_snapshot,
                "recent_steps": traces.iter().rev().take(5).rev().map(|t| {
                    json!({
                        "step_index": t.step_index,
                        "action": t.action,
                        "target": t.target,
                        "status": t.status,
                        "observed": t.observed,
                    })
                }).collect::<Vec<_>>(),
            });

            let request = LlmRequest {
                system_instruction: Some(
                    "You are an autonomous E2E browser QA executor. Inspect the compact \
                     page snapshot and recent steps, then call exactly ONE tool to advance \
                     the scenario objective. Call complete_scenario when finished or \
                     request_human_intervention if blocked by CAPTCHA/2FA."
                        .to_string(),
                ),
                messages: vec![LlmMessage {
                    role: "user".to_string(),
                    content: serde_json::to_string(&prompt_payload)
                        .map_err(|e| OrchestratorError::InvalidLlmResponse(e.to_string()))?,
                }],
                tools: tools.clone(),
                json_mode: false,
            };

            let response = client.generate(request).await?;
            let Some(call) = response.tool_calls.into_iter().next() else {
                let reason = response
                    .text
                    .unwrap_or_else(|| "Model returned no tool call".to_string());
                return Ok(ScenarioExecutionResult {
                    scenario_code: scenario_code.to_string(),
                    outcome: ExecutorOutcome::Failed { reason },
                    traces,
                    screenshots,
                });
            };

            let (target, value) = extract_target_value(&call);
            let signature = (call.name.clone(), target.clone(), value.clone());
            if last_signature.as_ref() == Some(&signature) {
                repeat_count += 1;
            } else {
                last_signature = Some(signature);
                repeat_count = 1;
            }

            if repeat_count >= self.stall_threshold {
                let reason = format!(
                    "Stalled after {} identical '{}' calls (target: {:?})",
                    repeat_count, call.name, target
                );
                return Ok(ScenarioExecutionResult {
                    scenario_code: scenario_code.to_string(),
                    outcome: ExecutorOutcome::Stalled { reason },
                    traces,
                    screenshots,
                });
            }

            if call.name == "complete_scenario" {
                let summary = arg_str(&call.arguments, "summary")
                    .unwrap_or_else(|| "Scenario completed".to_string());
                let trace = StepTrace {
                    id: Uuid::new_v4(),
                    run_id,
                    scenario_code: scenario_code.to_string(),
                    step_index: step_idx as i64,
                    action: call.name,
                    target: None,
                    value: None,
                    observed: summary.clone(),
                    status: "ok".to_string(),
                    duration_ms: 0,
                    created_at: Utc::now(),
                };
                let _ = event_tx
                    .send(RunnerEvent::StepRecorded {
                        run_id,
                        scenario_code: scenario_code.to_string(),
                        step_index: trace.step_index,
                        action: trace.action.clone(),
                        observed: trace.observed.clone(),
                    })
                    .await;
                traces.push(trace);
                return Ok(ScenarioExecutionResult {
                    scenario_code: scenario_code.to_string(),
                    outcome: ExecutorOutcome::Completed { summary },
                    traces,
                    screenshots,
                });
            }

            if call.name == "request_human_intervention" {
                let reason = arg_str(&call.arguments, "reason")
                    .unwrap_or_else(|| "Human intervention requested by executor".to_string());
                let _ = event_tx
                    .send(RunnerEvent::HumanInterventionRequired {
                        run_id,
                        scenario_code: scenario_code.to_string(),
                        reason: reason.clone(),
                    })
                    .await;
                return Ok(ScenarioExecutionResult {
                    scenario_code: scenario_code.to_string(),
                    outcome: ExecutorOutcome::PausedForHuman { reason },
                    traces,
                    screenshots,
                });
            }

            let started = Instant::now();
            let exec_outcome =
                execute_browser_tool(&call, driver, &mut current_snapshot, &mut screenshots);
            let elapsed_ms = started.elapsed().as_millis() as i64;

            let (status, observed) = match exec_outcome {
                Ok(obs) => ("ok".to_string(), obs),
                Err(err) => ("error".to_string(), err.to_string()),
            };

            if call.name == "screenshot"
                && status == "ok"
                && let Some(path) = screenshots.last()
            {
                let label = target.clone().unwrap_or_else(|| "screenshot".to_string());
                let sha256 = compute_screenshot_sha256(&label, path);
                let _ = event_tx
                    .send(RunnerEvent::ScreenshotCaptured {
                        run_id,
                        label,
                        file_path: path.clone(),
                        sha256,
                    })
                    .await;
            }

            let trace = StepTrace {
                id: Uuid::new_v4(),
                run_id,
                scenario_code: scenario_code.to_string(),
                step_index: step_idx as i64,
                action: call.name,
                target,
                value,
                observed: observed.clone(),
                status,
                duration_ms: elapsed_ms,
                created_at: Utc::now(),
            };

            let _ = event_tx
                .send(RunnerEvent::StepRecorded {
                    run_id,
                    scenario_code: scenario_code.to_string(),
                    step_index: trace.step_index,
                    action: trace.action.clone(),
                    observed,
                })
                .await;

            traces.push(trace);
        }

        Ok(ScenarioExecutionResult {
            scenario_code: scenario_code.to_string(),
            outcome: ExecutorOutcome::BudgetExhausted {
                max_steps: self.max_steps,
            },
            traces,
            screenshots,
        })
    }
}

fn compute_screenshot_sha256(label: &str, path: &str) -> String {
    let mut acc = HostFactsAccumulator::new();
    match acc.record_screenshot(label, path) {
        Ok(verified) => verified.sha256,
        Err(_) => String::new(),
    }
}

fn execute_browser_tool(
    call: &ToolCall,
    driver: &mut dyn BrowserDriver,
    current_snapshot: &mut PageSnapshot,
    screenshots: &mut Vec<String>,
) -> Result<String, OrchestratorError> {
    match call.name.as_str() {
        "navigate" => {
            let url = required_str(&call.arguments, "url")?;
            let snap = driver.navigate(&url)?;
            let obs = format!("Navigated to {} ({})", snap.url, snap.title);
            *current_snapshot = snap;
            Ok(obs)
        }
        "snapshot" => {
            let snap = driver.snapshot()?;
            let obs = format!(
                "Snapshot {} ({} interactive elements)",
                snap.url,
                snap.elements.len()
            );
            *current_snapshot = snap;
            Ok(obs)
        }
        "click" => {
            let target = required_str(&call.arguments, "target")?;
            let snap = driver.click(&target)?;
            let obs = format!("Clicked '{target}' -> {}", snap.url);
            *current_snapshot = snap;
            Ok(obs)
        }
        "fill" => {
            let target = required_str(&call.arguments, "target")?;
            let value = required_str(&call.arguments, "value")?;
            let snap = driver.fill(&target, &value)?;
            let obs = format!("Filled '{target}'");
            *current_snapshot = snap;
            Ok(obs)
        }
        "select" => {
            let target = required_str(&call.arguments, "target")?;
            let option = required_str(&call.arguments, "option")?;
            let snap = driver.select(&target, &option)?;
            let obs = format!("Selected '{option}' in '{target}'");
            *current_snapshot = snap;
            Ok(obs)
        }
        "press" => {
            let key = required_str(&call.arguments, "key")?;
            let snap = driver.press(&key)?;
            let obs = format!("Pressed '{key}'");
            *current_snapshot = snap;
            Ok(obs)
        }
        "wait_for" => {
            let condition = required_str(&call.arguments, "condition")?;
            driver.wait_for(&condition)?;
            Ok(format!("Waited for '{condition}'"))
        }
        "reload" => {
            let snap = driver.reload()?;
            let obs = format!("Reloaded {}", snap.url);
            *current_snapshot = snap;
            Ok(obs)
        }
        "screenshot" => {
            let label = required_str(&call.arguments, "label")?;
            let path = driver.screenshot(&label)?;
            screenshots.push(path.clone());
            Ok(format!("Captured screenshot '{label}' at {path}"))
        }
        other => Err(OrchestratorError::InvalidLlmResponse(format!(
            "Unknown tool '{other}'"
        ))),
    }
}

fn arg_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

fn required_str(args: &Value, key: &str) -> Result<String, OrchestratorError> {
    arg_str(args, key).ok_or_else(|| {
        OrchestratorError::InvalidLlmResponse(format!("Tool call missing string argument '{key}'"))
    })
}

fn extract_target_value(call: &ToolCall) -> (Option<String>, Option<String>) {
    match call.name.as_str() {
        "navigate" => (arg_str(&call.arguments, "url"), None),
        "click" => (arg_str(&call.arguments, "target"), None),
        "fill" => (
            arg_str(&call.arguments, "target"),
            arg_str(&call.arguments, "value"),
        ),
        "select" => (
            arg_str(&call.arguments, "target"),
            arg_str(&call.arguments, "option"),
        ),
        "press" => (arg_str(&call.arguments, "key"), None),
        "wait_for" => (arg_str(&call.arguments, "condition"), None),
        "screenshot" => (arg_str(&call.arguments, "label"), None),
        _ => (None, None),
    }
}
