use recette_core::RunnerEvent;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::mpsc;

#[derive(Debug, Error)]
pub enum OrchestratorError {
    #[error("Missing API key for provider {0}")]
    MissingApiKey(String),
    #[error("Event channel closed")]
    ChannelClosed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LlmProvider {
    Gemini,
    OpenAiCompatible,
}

impl LlmProvider {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Gemini => "gemini",
            Self::OpenAiCompatible => "openai_compatible",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Gemini => "Gemini API",
            Self::OpenAiCompatible => "OpenAI-Compatible",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrchestratorConfig {
    pub provider: LlmProvider,
    pub planner_model: String,
    pub executor_model: String,
    pub max_steps_per_scenario: usize,
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            provider: LlmProvider::Gemini,
            planner_model: "gemini-2.5-pro".to_string(),
            executor_model: "gemini-2.5-flash".to_string(),
            max_steps_per_scenario: 25,
        }
    }
}

pub struct Orchestrator {
    pub config: OrchestratorConfig,
    event_tx: mpsc::Sender<RunnerEvent>,
}

impl Orchestrator {
    pub fn new(config: OrchestratorConfig, event_tx: mpsc::Sender<RunnerEvent>) -> Self {
        Self { config, event_tx }
    }

    pub async fn emit(&self, event: RunnerEvent) -> Result<(), OrchestratorError> {
        self.event_tx
            .send(event)
            .await
            .map_err(|_| OrchestratorError::ChannelClosed)
    }
}
