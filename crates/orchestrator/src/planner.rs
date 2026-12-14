use recette_browser::PageSnapshot;
use recette_core::{HostVerifiedFacts, StepTrace};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::OrchestratorError;
use crate::llm::{LlmClient, LlmMessage, LlmRequest};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlannedScenario {
    pub code: String,
    pub module_name: String,
    pub title: String,
    pub objective: String,
    #[serde(default)]
    pub expected_outcomes: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FindingCategory {
    BlockingBug,
    CriticalBug,
    MediumBug,
    UiUxIssue,
    ChangeRequest,
}

impl FindingCategory {
    pub fn display_label(&self) -> &'static str {
        match self {
            Self::BlockingBug => "Blocking Bug",
            Self::CriticalBug => "Critical Bug",
            Self::MediumBug => "Medium Bug",
            Self::UiUxIssue => "UI/UX Issue",
            Self::ChangeRequest => "Change Request / Product Question",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClassifiedFinding {
    pub category: FindingCategory,
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub http_status: Option<u16>,
    #[serde(default)]
    pub route: Option<String>,
    #[serde(default)]
    pub rationale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum ReplanDecision {
    RetryWithGuidance { guidance: String },
    AbortAndClassify { reason: String },
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Planner;

impl Planner {
    pub fn new() -> Self {
        Self
    }

    pub async fn generate_scenarios(
        &self,
        client: &dyn LlmClient,
        spec_text: &str,
    ) -> Result<Vec<PlannedScenario>, OrchestratorError> {
        let request = LlmRequest {
            system_instruction: Some(
                "You are a senior QA engineer. Convert the product specification or test sheet \
                 into a JSON array of structured E2E scenarios. Each element must contain: \
                 code (string), module_name (string), title (string), objective (string), \
                 and expected_outcomes (array of strings). Return ONLY valid JSON."
                    .to_string(),
            ),
            messages: vec![LlmMessage {
                role: "user".to_string(),
                content: spec_text.to_string(),
            }],
            tools: Vec::new(),
            json_mode: true,
        };

        let response = client.generate(request).await?;
        let raw = response.text.ok_or_else(|| {
            OrchestratorError::InvalidLlmResponse("Planner returned empty text".to_string())
        })?;
        parse_json_response::<Vec<PlannedScenario>>(&raw)
    }

    pub async fn diagnose_and_replan(
        &self,
        client: &dyn LlmClient,
        objective: &str,
        recent_traces: &[StepTrace],
        snapshot: &PageSnapshot,
    ) -> Result<ReplanDecision, OrchestratorError> {
        let payload = json!({
            "objective": objective,
            "recent_traces": recent_traces,
            "current_snapshot": snapshot,
        });

        let request = LlmRequest {
            system_instruction: Some(
                "You are diagnosing a stalled or failing browser QA execution. \
                 Return a single JSON object with either \
                 {\"decision\":\"retry_with_guidance\",\"guidance\":\"...\"} or \
                 {\"decision\":\"abort_and_classify\",\"reason\":\"...\"}. Return ONLY valid JSON."
                    .to_string(),
            ),
            messages: vec![LlmMessage {
                role: "user".to_string(),
                content: serde_json::to_string(&payload)
                    .map_err(|e| OrchestratorError::InvalidLlmResponse(e.to_string()))?,
            }],
            tools: Vec::new(),
            json_mode: true,
        };

        let response = client.generate(request).await?;
        let raw = response.text.ok_or_else(|| {
            OrchestratorError::InvalidLlmResponse("Replan returned empty text".to_string())
        })?;
        parse_json_response::<ReplanDecision>(&raw)
    }

    pub async fn classify_findings(
        &self,
        client: &dyn LlmClient,
        objective: &str,
        traces: &[StepTrace],
        facts: &HostVerifiedFacts,
    ) -> Result<Vec<ClassifiedFinding>, OrchestratorError> {
        let payload = json!({
            "objective": objective,
            "traces": traces,
            "host_verified_facts": facts,
        });

        let request = LlmRequest {
            system_instruction: Some(
                "You are a senior QA lead classifying observed anomalies strictly from \
                 host-verified facts and step traces. Return a JSON array of findings where \
                 each item has: category (one of \"blocking_bug\", \"critical_bug\", \
                 \"medium_bug\", \"ui_ux_issue\", \"change_request\"), title, description, \
                 optional http_status, optional route, optional rationale. Return ONLY valid JSON."
                    .to_string(),
            ),
            messages: vec![LlmMessage {
                role: "user".to_string(),
                content: serde_json::to_string(&payload)
                    .map_err(|e| OrchestratorError::InvalidLlmResponse(e.to_string()))?,
            }],
            tools: Vec::new(),
            json_mode: true,
        };

        let response = client.generate(request).await?;
        let raw = response.text.ok_or_else(|| {
            OrchestratorError::InvalidLlmResponse(
                "Finding classification returned empty text".to_string(),
            )
        })?;
        parse_json_response::<Vec<ClassifiedFinding>>(&raw)
    }
}

pub fn strip_markdown_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```json") {
        if let Some(inner) = rest.strip_suffix("```") {
            return inner.trim();
        }
    } else if let Some(rest) = trimmed.strip_prefix("```")
        && let Some(inner) = rest.strip_suffix("```")
    {
        return inner.trim();
    }
    trimmed
}

fn parse_json_response<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T, OrchestratorError> {
    let cleaned = strip_markdown_fences(raw);
    serde_json::from_str::<T>(cleaned)
        .map_err(|e| OrchestratorError::InvalidLlmResponse(format!("{e}: {cleaned}")))
}
