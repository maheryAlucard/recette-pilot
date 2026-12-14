use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Project {
    pub id: Uuid,
    pub name: String,
    pub base_url: String,
    pub run_prefix: String,
    pub active_environment: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NewProject {
    pub name: String,
    pub base_url: String,
    pub run_prefix: String,
    pub active_environment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Account {
    pub id: Uuid,
    pub project_id: Uuid,
    pub role_label: String,
    pub username_or_email: String,
    pub login_mode: String,
    pub secret_key_ref: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NewAccount {
    pub project_id: Uuid,
    pub role_label: String,
    pub username_or_email: String,
    pub login_mode: String,
    pub secret_key_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TestSuite {
    pub id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    pub language: String,
    pub yaml_source: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Scenario {
    pub id: Uuid,
    pub suite_id: Uuid,
    pub code: String,
    pub module_name: String,
    pub title: String,
    pub account_role: Option<String>,
    pub routes_json: String,
    pub steps_json: String,
    pub cross_checks_json: String,
    pub capture_screenshot: bool,
    pub sort_order: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Pending,
    Running,
    Passed,
    Partial,
    Failed,
    Aborted,
}

impl RunStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Passed => "passed",
            Self::Partial => "partial",
            Self::Failed => "failed",
            Self::Aborted => "aborted",
        }
    }

    pub fn from_str_lossy(value: &str) -> Self {
        match value {
            "running" => Self::Running,
            "passed" => Self::Passed,
            "partial" => Self::Partial,
            "failed" => Self::Failed,
            "aborted" => Self::Aborted,
            _ => Self::Pending,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Run {
    pub id: Uuid,
    pub project_id: Uuid,
    pub suite_id: Option<Uuid>,
    pub run_prefix: String,
    pub status: RunStatus,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub summary_json: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StepTrace {
    pub id: Uuid,
    pub run_id: Uuid,
    pub scenario_code: String,
    pub step_index: i64,
    pub action: String,
    pub target: Option<String>,
    pub value: Option<String>,
    pub observed: String,
    pub status: String,
    pub duration_ms: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    Screenshot,
    Video,
    NetworkLog,
    ConsoleLog,
    TraceArchive,
}

impl ArtifactKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Screenshot => "screenshot",
            Self::Video => "video",
            Self::NetworkLog => "network_log",
            Self::ConsoleLog => "console_log",
            Self::TraceArchive => "trace_archive",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EvidenceArtifact {
    pub id: Uuid,
    pub run_id: Uuid,
    pub scenario_code: Option<String>,
    pub kind: ArtifactKind,
    pub label: String,
    pub file_path: String,
    pub sha256: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FindingSeverity {
    Blocking,
    Critical,
    Medium,
    UiUx,
}

impl FindingSeverity {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Blocking => "blocking",
            Self::Critical => "critical",
            Self::Medium => "medium",
            Self::UiUx => "ui_ux",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Anomaly {
    pub id: Uuid,
    pub run_id: Uuid,
    pub scenario_code: Option<String>,
    pub severity: FindingSeverity,
    pub title: String,
    pub description: String,
    pub http_status: Option<u16>,
    pub route: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChangeRequest {
    pub id: Uuid,
    pub run_id: Uuid,
    pub scenario_code: Option<String>,
    pub title: String,
    pub rationale: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HttpErrorFact {
    pub method: String,
    pub url: String,
    pub status: u16,
    pub response_snippet: Option<String>,
    pub timestamp: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HostVerifiedFacts {
    pub visited_origins: Vec<String>,
    pub blocked_origins: Vec<String>,
    pub http_errors: Vec<HttpErrorFact>,
    pub console_errors: Vec<String>,
    pub screenshot_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunnerEvent {
    RunStarted {
        run_id: Uuid,
        project_id: Uuid,
    },
    StepRecorded {
        run_id: Uuid,
        scenario_code: String,
        step_index: i64,
        action: String,
        observed: String,
    },
    HttpErrorObserved {
        run_id: Uuid,
        fact: HttpErrorFact,
    },
    ScreenshotCaptured {
        run_id: Uuid,
        label: String,
        file_path: String,
        sha256: String,
    },
    HumanInterventionRequired {
        run_id: Uuid,
        scenario_code: String,
        reason: String,
    },
    FindingRecorded {
        run_id: Uuid,
        scenario_code: String,
        category: String,
        title: String,
    },
    RunCompleted {
        run_id: Uuid,
        status: RunStatus,
    },
    Log {
        level: String,
        message: String,
    },
}
