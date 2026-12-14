use std::collections::BTreeMap;

use recette_browser::{BrowserDriver, BrowserError};
use recette_core::{RunnerEvent, substitute_template};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::OrchestratorError;
use crate::executor::{Executor, ExecutorOutcome};
use crate::llm::LlmClient;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReplayStep {
    pub index: i64,
    pub action: String,
    pub target: Option<String>,
    pub value: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ReplayOutcome {
    ReplayedDeterministically {
        steps_executed: usize,
    },
    ReplayedWithAiFallback {
        deterministic_steps: usize,
        fallback_outcome: ExecutorOutcome,
    },
    Failed {
        step_index: i64,
        reason: String,
    },
}

/// Deterministic Replay runner that executes recorded steps with 0 LLM calls,
/// falling back to the AI Executor only if a browser action fails (e.g. changed selector).
#[derive(Debug, Clone, Default)]
pub struct ReplayRunner {
    pub executor: Executor,
}

impl ReplayRunner {
    pub fn new(executor: Executor) -> Self {
        Self { executor }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn replay_scenario(
        &self,
        run_id: Uuid,
        scenario_code: &str,
        objective: &str,
        steps: &[ReplayStep],
        vars: &BTreeMap<String, String>,
        driver: &mut dyn BrowserDriver,
        fallback_client: Option<&dyn LlmClient>,
        event_tx: &mpsc::Sender<RunnerEvent>,
    ) -> Result<ReplayOutcome, OrchestratorError> {
        let mut executed = 0usize;

        for step in steps {
            let target = step.target.as_deref().map(|t| substitute_template(t, vars));
            let value = step.value.as_deref().map(|v| substitute_template(v, vars));

            match execute_deterministic_step(&step.action, target.as_deref(), value.as_deref(), driver) {
                Ok(observed) => {
                    executed += 1;
                    let _ = event_tx
                        .send(RunnerEvent::StepRecorded {
                            run_id,
                            scenario_code: scenario_code.to_string(),
                            step_index: step.index,
                            action: step.action.clone(),
                            observed,
                        })
                        .await;
                }
                Err(err) => {
                    if let Some(client) = fallback_client {
                        let _ = event_tx
                            .send(RunnerEvent::Log {
                                level: "warn".to_string(),
                                message: format!(
                                    "[{scenario_code}] Deterministic replay failed at step {} ({}): {err}. Falling back to AI Executor.",
                                    step.index, step.action
                                ),
                            })
                            .await;
                        let fallback_res = self
                            .executor
                            .run_scenario(run_id, scenario_code, objective, driver, client, event_tx)
                            .await?;
                        return Ok(ReplayOutcome::ReplayedWithAiFallback {
                            deterministic_steps: executed,
                            fallback_outcome: fallback_res.outcome,
                        });
                    }
                    return Ok(ReplayOutcome::Failed {
                        step_index: step.index,
                        reason: err.to_string(),
                    });
                }
            }
        }

        Ok(ReplayOutcome::ReplayedDeterministically {
            steps_executed: executed,
        })
    }
}

fn execute_deterministic_step(
    action: &str,
    target: Option<&str>,
    value: Option<&str>,
    driver: &mut dyn BrowserDriver,
) -> Result<String, BrowserError> {
    match action {
        "navigate" => {
            let url = target.ok_or_else(|| {
                BrowserError::ActionFailed("Replay 'navigate' missing target URL".to_string())
            })?;
            let snap = driver.navigate(url)?;
            Ok(format!("Navigated to {}", snap.url))
        }
        "snapshot" => {
            let snap = driver.snapshot()?;
            Ok(format!("Snapshot {} ({} elements)", snap.url, snap.elements.len()))
        }
        "click" => {
            let t = target.ok_or_else(|| {
                BrowserError::ActionFailed("Replay 'click' missing target".to_string())
            })?;
            let snap = driver.click(t)?;
            Ok(format!("Clicked '{t}' -> {}", snap.url))
        }
        "fill" => {
            let t = target.ok_or_else(|| {
                BrowserError::ActionFailed("Replay 'fill' missing target".to_string())
            })?;
            let v = value.unwrap_or("");
            driver.fill(t, v)?;
            Ok(format!("Filled '{t}'"))
        }
        "select" => {
            let t = target.ok_or_else(|| {
                BrowserError::ActionFailed("Replay 'select' missing target".to_string())
            })?;
            let opt = value.ok_or_else(|| {
                BrowserError::ActionFailed("Replay 'select' missing option value".to_string())
            })?;
            driver.select(t, opt)?;
            Ok(format!("Selected '{opt}' in '{t}'"))
        }
        "press" => {
            let key = target.or(value).ok_or_else(|| {
                BrowserError::ActionFailed("Replay 'press' missing key".to_string())
            })?;
            driver.press(key)?;
            Ok(format!("Pressed '{key}'"))
        }
        "wait_for" => {
            let cond = target.or(value).ok_or_else(|| {
                BrowserError::ActionFailed("Replay 'wait_for' missing condition".to_string())
            })?;
            driver.wait_for(cond)?;
            Ok(format!("Waited for '{cond}'"))
        }
        "reload" => {
            let snap = driver.reload()?;
            Ok(format!("Reloaded {}", snap.url))
        }
        "screenshot" => {
            let label = target.unwrap_or("replay");
            let path = driver.screenshot(label)?;
            Ok(format!("Captured screenshot '{label}' at {path}"))
        }
        other => Err(BrowserError::ActionFailed(format!(
            "Unsupported replay action '{other}'"
        ))),
    }
}
