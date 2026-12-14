use std::collections::BTreeMap;
use std::path::PathBuf;

use recette_core::{Anomaly, ChangeRequest, StepTrace, TestDataRegistry};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::SanitizationViolation;

#[derive(Debug, Error)]
pub enum ExportError {
    #[error("I/O error: {0}")]
    Io(String),
    #[error("DOCX build error: {0}")]
    Docx(String),
    #[error("Sanitization gate failed with {count} violation(s)", count = .0.len())]
    SanitizationFailed(Vec<SanitizationViolation>),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScenarioReportStatus {
    Conforme,
    Anomalie,
    Bloquant,
}

impl ScenarioReportStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Conforme => "Conforme",
            Self::Anomalie => "Anomalie",
            Self::Bloquant => "Bloquant",
        }
    }

    pub fn fill_hex(&self) -> &'static str {
        match self {
            Self::Conforme => "E6F4EA",
            Self::Anomalie => "FEF7E0",
            Self::Bloquant => "FCE8E6",
        }
    }

    pub fn text_hex(&self) -> &'static str {
        match self {
            Self::Conforme => "137333",
            Self::Anomalie => "B06000",
            Self::Bloquant => "C5221F",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScenarioReportRow {
    pub id: String,
    pub module: String,
    pub title: String,
    pub status: ScenarioReportStatus,
    pub observations: String,
    #[serde(default)]
    pub http_statuses: Vec<u16>,
    #[serde(default)]
    pub routes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScreenshotFigure {
    pub caption: String,
    pub file_path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BrandingTemplate {
    #[serde(default)]
    pub logo_path: Option<PathBuf>,
    #[serde(default)]
    pub header_text: Option<String>,
    #[serde(default)]
    pub footer_text: Option<String>,
    #[serde(default = "default_accent_color")]
    pub accent_color_hex: String,
}

fn default_accent_color() -> String {
    "1A73E8".to_string()
}

impl Default for BrandingTemplate {
    fn default() -> Self {
        Self {
            logo_path: None,
            header_text: None,
            footer_text: None,
            accent_color_hex: default_accent_color(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct KpiSummary {
    pub total: usize,
    pub conformes: usize,
    pub anomalies: usize,
    pub bloquant: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecetteReportData {
    pub project_name: String,
    pub target_url: String,
    pub environment: String,
    pub test_date: String,
    pub roles_covered: Vec<String>,
    pub executive_narrative: String,
    #[serde(default)]
    pub variables: BTreeMap<String, String>,
    #[serde(default)]
    pub registry: TestDataRegistry,
    #[serde(default)]
    pub scenarios: Vec<ScenarioReportRow>,
    #[serde(default)]
    pub traces: Vec<StepTrace>,
    #[serde(default)]
    pub anomalies: Vec<Anomaly>,
    #[serde(default)]
    pub change_requests: Vec<ChangeRequest>,
    #[serde(default)]
    pub screenshots: Vec<ScreenshotFigure>,
    #[serde(default)]
    pub branding: BrandingTemplate,
}

impl RecetteReportData {
    pub fn kpi_summary(&self) -> KpiSummary {
        let total = self.scenarios.len();
        let conformes = self
            .scenarios
            .iter()
            .filter(|s| s.status == ScenarioReportStatus::Conforme)
            .count();
        let bloquant = self
            .scenarios
            .iter()
            .filter(|s| s.status == ScenarioReportStatus::Bloquant)
            .count();
        let anomalies = self
            .scenarios
            .iter()
            .filter(|s| s.status == ScenarioReportStatus::Anomalie)
            .count();
        KpiSummary {
            total,
            conformes,
            anomalies,
            bloquant,
        }
    }
}
