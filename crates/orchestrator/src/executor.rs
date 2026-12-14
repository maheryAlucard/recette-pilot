use std::fmt::Write as _;
use std::time::Instant;

use chrono::Utc;
use recette_browser::{BrowserDriver, HostFactsAccumulator, PageSnapshot};
use recette_core::{RunnerEvent, StepTrace};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::OrchestratorError;
use crate::llm::{InlineImage, LlmClient, LlmMessage, LlmRequest, ToolCall, ToolSpec};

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
            description: "Click an interactive element by @index (e.g. '@0') or selector/label."
                .to_string(),
            parameters: json!({
                "type": "object",
                "properties": { "target": { "type": "string" } },
                "required": ["target"]
            }),
        },
        ToolSpec {
            name: "fill".to_string(),
            description: "Fill an input field identified by @index (e.g. '@1') or selector/label with a value.".to_string(),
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
            description: "Select an option in a dropdown identified by @index (e.g. '@2') or selector/label.".to_string(),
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
            name: "inspect_visual".to_string(),
            description: "Capture a lightweight viewport screenshot so you can visually inspect layout, icons, canvas, or blocking overlays on the next turn."
                .to_string(),
            parameters: json!({
                "type": "object",
                "properties": { "reason": { "type": "string" } }
            }),
        },
        ToolSpec {
            name: "click_at".to_string(),
            description: "Click at viewport pixel coordinates (x, y) as a fallback for canvas or non-semantic controls seen via inspect_visual."
                .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "x": { "type": "number" },
                    "y": { "type": "number" }
                },
                "required": ["x", "y"]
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

/// Format a `PageSnapshot` into a compact, token-efficient plain-text representation.
pub fn format_compact_snapshot(snapshot: &PageSnapshot) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "URL: {}", snapshot.url);
    let _ = writeln!(out, "Title: {}", snapshot.title);
    if let Some(modal) = &snapshot.active_modal {
        let _ = writeln!(out, "Modal: {modal}");
    }
    if !snapshot.alerts.is_empty() {
        let _ = writeln!(out, "Alerts: {}", snapshot.alerts.join(" | "));
    }
    let _ = writeln!(out, "Elements ({}):", snapshot.elements.len());
    for el in &snapshot.elements {
        let _ = write!(out, "[@{}] {} \"{}\"", el.index, el.role, el.label);
        if let Some(name) = &el.name
            && !name.is_empty()
        {
            let _ = write!(out, " name={name}");
        }
        if let Some(val) = &el.value
            && !val.is_empty()
        {
            let _ = write!(out, " val=\"{val}\"");
        }
        if el.required {
            out.push_str(" req");
        }
        if el.disabled {
            out.push_str(" disabled");
        }
        out.push('\n');
    }
    out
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
        let initial_snapshot = driver.snapshot()?;
        self.run_scenario_with_snapshot(
            run_id,
            scenario_code,
            objective,
            initial_snapshot,
            driver,
            client,
            event_tx,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn run_scenario_with_snapshot(
        &self,
        run_id: Uuid,
        scenario_code: &str,
        objective: &str,
        initial_snapshot: PageSnapshot,
        driver: &mut dyn BrowserDriver,
        client: &dyn LlmClient,
        event_tx: &mpsc::Sender<RunnerEvent>,
    ) -> Result<ScenarioExecutionResult, OrchestratorError> {
        let mut current_snapshot = initial_snapshot;
        let mut traces: Vec<StepTrace> = Vec::new();
        let mut screenshots: Vec<String> = Vec::new();
        let mut last_signature: Option<(String, Option<String>, Option<String>)> = None;
        let mut repeat_count: usize = 0;
        let mut step_idx: usize = 0;
        let mut pending_visual: Option<InlineImage> = None;

        let tools = browser_tool_specs();

        while step_idx < self.max_steps {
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

            let mut prompt = String::new();
            let _ = writeln!(prompt, "Scenario: {scenario_code}");
            let _ = writeln!(prompt, "Objective:\n{objective}");
            let _ = writeln!(prompt, "Step: {step_idx}/{}", self.max_steps);
            if !traces.is_empty() {
                prompt.push_str("Recent steps:\n");
                for t in traces.iter().rev().take(6).rev() {
                    let tgt = t.target.as_deref().unwrap_or("");
                    let _ = writeln!(
                        prompt,
                        "- #{} {}({}) [{}]: {}",
                        t.step_index, t.action, tgt, t.status, t.observed
                    );
                }
            }
            prompt.push_str("Page:\n");
            prompt.push_str(&format_compact_snapshot(&current_snapshot));
            if pending_visual.is_some() {
                prompt.push_str("\nNote: Current viewport screenshot attached for visual inspection.");
            }

            let user_message = match pending_visual.take() {
                Some(img) => LlmMessage::user_with_image(prompt, img),
                None => LlmMessage::user(prompt),
            };

            let request = LlmRequest {
                system_instruction: Some(
                    "You are an autonomous E2E browser QA executor. Reference elements by @index \
                     (e.g. '@0'). You may batch consecutive same-page form actions (fill, select, \
                     click) in a single turn to execute fast; stop the batch at any navigation or \
                     submit click. Call inspect_visual if you need to see layout, unlabeled icons, \
                     canvas, or overlays. Call complete_scenario once verified or \
                     request_human_intervention if blocked by CAPTCHA/2FA."
                        .to_string(),
                ),
                messages: vec![user_message],
                tools: tools.clone(),
                json_mode: false,
                force_tool_call: true,
                thinking_level: Some("minimal".to_string()),
            };

            let response = client.generate(request).await?;
            if response.tool_calls.is_empty() {
                let reason = response
                    .text
                    .unwrap_or_else(|| "Model returned no tool call".to_string());
                return Ok(ScenarioExecutionResult {
                    scenario_code: scenario_code.to_string(),
                    outcome: ExecutorOutcome::Failed { reason },
                    traces,
                    screenshots,
                });
            }

            let batch_len = response.tool_calls.len();
            let mut snapshot_dirty = false;

            for (batch_idx, call) in response.tool_calls.into_iter().enumerate() {
                if step_idx >= self.max_steps {
                    return Ok(ScenarioExecutionResult {
                        scenario_code: scenario_code.to_string(),
                        outcome: ExecutorOutcome::BudgetExhausted {
                            max_steps: self.max_steps,
                        },
                        traces,
                        screenshots,
                    });
                }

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

                if call.name == "inspect_visual" {
                    let started = Instant::now();
                    let (status, observed) = match driver.capture_viewport_jpeg(60) {
                        Ok(b64) => {
                            pending_visual = Some(InlineImage {
                                mime_type: "image/jpeg".to_string(),
                                data_base64: b64,
                            });
                            (
                                "ok".to_string(),
                                "Captured viewport screenshot for visual inspection".to_string(),
                            )
                        }
                        Err(err) => ("error".to_string(), err.to_string()),
                    };
                    let elapsed_ms = started.elapsed().as_millis() as i64;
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
                    step_idx += 1;
                    break;
                }

                let url_before = current_snapshot.url.clone();
                let is_mid_batch_form = batch_idx + 1 < batch_len
                    && matches!(call.name.as_str(), "fill" | "select" | "press");
                let started = Instant::now();
                let exec_outcome = execute_browser_tool(
                    &call,
                    driver,
                    &mut current_snapshot,
                    &mut screenshots,
                    is_mid_batch_form,
                );
                let elapsed_ms = started.elapsed().as_millis() as i64;

                let (status, observed) = match exec_outcome {
                    Ok(obs) => {
                        if is_mid_batch_form {
                            snapshot_dirty = true;
                        } else if matches!(
                            call.name.as_str(),
                            "navigate"
                                | "snapshot"
                                | "click"
                                | "fill"
                                | "select"
                                | "press"
                                | "reload"
                                | "click_at"
                        ) {
                            snapshot_dirty = false;
                        }
                        ("ok".to_string(), obs)
                    }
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
                    status: status.clone(),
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
                step_idx += 1;

                if status == "error" {
                    if let Ok(b64) = driver.capture_viewport_jpeg(60) {
                        pending_visual = Some(InlineImage {
                            mime_type: "image/jpeg".to_string(),
                            data_base64: b64,
                        });
                    }
                    break;
                }

                if current_snapshot.url != url_before {
                    break;
                }
            }

            if snapshot_dirty
                && let Ok(snap) = driver.snapshot()
            {
                current_snapshot = snap;
            }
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
    skip_snapshot: bool,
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
            if skip_snapshot {
                driver.fill_no_snapshot(&target, &value)?;
            } else {
                *current_snapshot = driver.fill(&target, &value)?;
            }
            Ok(format!("Filled '{target}'"))
        }
        "select" => {
            let target = required_str(&call.arguments, "target")?;
            let option = required_str(&call.arguments, "option")?;
            if skip_snapshot {
                driver.select_no_snapshot(&target, &option)?;
            } else {
                *current_snapshot = driver.select(&target, &option)?;
            }
            Ok(format!("Selected '{option}' in '{target}'"))
        }
        "press" => {
            let key = required_str(&call.arguments, "key")?;
            if skip_snapshot {
                driver.press_no_snapshot(&key)?;
            } else {
                *current_snapshot = driver.press(&key)?;
            }
            Ok(format!("Pressed '{key}'"))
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
        "click_at" => {
            let x = required_f64(&call.arguments, "x")?;
            let y = required_f64(&call.arguments, "y")?;
            let snap = driver.click_at(x, y)?;
            let obs = format!("Clicked at ({x:.0}, {y:.0}) -> {}", snap.url);
            *current_snapshot = snap;
            Ok(obs)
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

fn arg_f64(args: &Value, key: &str) -> Option<f64> {
    args.get(key).and_then(|v| v.as_f64())
}

fn required_f64(args: &Value, key: &str) -> Result<f64, OrchestratorError> {
    arg_f64(args, key).ok_or_else(|| {
        OrchestratorError::InvalidLlmResponse(format!(
            "Tool call missing numeric argument '{key}'"
        ))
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
        "inspect_visual" => (arg_str(&call.arguments, "reason"), None),
        "click_at" => (
            arg_f64(&call.arguments, "x")
                .zip(arg_f64(&call.arguments, "y"))
                .map(|(x, y)| format!("{x},{y}")),
            None,
        ),
        _ => (None, None),
    }
}
