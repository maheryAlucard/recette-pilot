pub mod diff;
pub mod importer;
pub mod plan;
pub mod registry;

pub use diff::{
    AnomalyFingerprint, DiffChange, RunComparisonInput, RunDiff, ScenarioDiff,
    ScenarioOutcomeSummary, compute_run_diff,
};
pub use importer::{export_plan_to_yaml, import_markdown_protocol};
pub use plan::{AccountSpec, PlanError, ScenarioSpec, SuiteMeta, TestPlan, substitute_template};
pub use registry::{BalanceSnapshot, CreatedEntity, TestDataRegistry};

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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn yaml_and_json_plan_parse_and_substitute_nested_variables() {
        let yaml = r#"
suite:
  name: "Bluestocks E2E Recette"
  base_url: "https://dev.bluestocks.xyz"
  language: "fr"
variables:
  RUN_PREFIX: "RECETTE-"
  MAGASIN_NAME: "Magasin principal (M1)"
  SUPPLIER_NAME: "{{RUN_PREFIX}}FRN-01"
accounts:
  gerant:
    role: "Gérant"
    email: "gerant@magasin.mg"
    login_mode: "test_account_button"
scenarios:
  - id: "T08"
    module: "Approvisionnement / Achat"
    title: "Création {{SUPPLIER_NAME}} dans {{MAGASIN_NAME}}"
    account: "gerant"
    routes:
      - "/purchases/avant-saisie/create"
    steps:
      - "Sélectionner {{SUPPLIER_NAME}}, N° {{RUN_PREFIX}}T08"
    cross_checks:
      - "Aucune erreur HTTP 500"
    capture_screenshot: true
"#;
        let plan = TestPlan::parse_auto(yaml).unwrap();
        assert_eq!(plan.suite.name, "Bluestocks E2E Recette");
        assert_eq!(plan.accounts["gerant"].role, "Gérant");

        let mut overrides = BTreeMap::new();
        overrides.insert("RUN_PREFIX".to_string(), "R2-".to_string());
        let materialized = plan.materialize(&overrides);

        assert_eq!(
            materialized.scenarios[0].title,
            "Création R2-FRN-01 dans Magasin principal (M1)"
        );
        assert_eq!(
            materialized.scenarios[0].steps[0],
            "Sélectionner R2-FRN-01, N° R2-T08"
        );

        let json_plan = serde_json::to_string(&plan).unwrap();
        let parsed_json = TestPlan::parse_auto(&json_plan).unwrap();
        assert_eq!(parsed_json.scenarios[0].id, "T08");
    }

    #[test]
    fn registry_tracks_entities_balances_and_exports_template_vars() {
        let mut reg = TestDataRegistry::new();
        reg.set_var("RUN_PREFIX", "RECETTE-");
        reg.register_entity(
            "supplier_invoice",
            "107",
            Some("FI-M1-122026-00001".to_string()),
            Some("RECETTE-T08".to_string()),
            "T08",
        );
        reg.record_balance("Stock M1", "units", 10.0, 25.0, "T08");

        assert_eq!(reg.balances[0].delta(), 15.0);
        let vars = reg.as_template_vars();
        assert_eq!(vars["RUN_PREFIX"], "RECETTE-");
        assert_eq!(vars["LAST_SUPPLIER_INVOICE_ID"], "107");
        assert_eq!(vars["LAST_SUPPLIER_INVOICE_CODE"], "FI-M1-122026-00001");
    }

    #[test]
    fn run_diff_detects_regressions_fixes_and_anomaly_deltas() {
        let base_id = Uuid::new_v4();
        let curr_id = Uuid::new_v4();

        let fixed_anomaly = AnomalyFingerprint {
            title: "500 on invoice save".to_string(),
            route: Some("/api/invoices".to_string()),
            http_status: Some(500),
            severity: FindingSeverity::Blocking,
        };
        let regressed_anomaly = AnomalyFingerprint {
            title: "403 on stock transfer".to_string(),
            route: Some("/api/stock".to_string()),
            http_status: Some(403),
            severity: FindingSeverity::Medium,
        };
        let persistent_anomaly = AnomalyFingerprint {
            title: "Button overflow".to_string(),
            route: Some("/dashboard".to_string()),
            http_status: None,
            severity: FindingSeverity::UiUx,
        };

        let baseline = RunComparisonInput {
            run_id: base_id,
            scenarios: vec![
                ScenarioOutcomeSummary {
                    scenario_id: "T01".to_string(),
                    status: "passed".to_string(),
                },
                ScenarioOutcomeSummary {
                    scenario_id: "T02".to_string(),
                    status: "failed".to_string(),
                },
            ],
            anomalies: vec![fixed_anomaly.clone(), persistent_anomaly.clone()],
        };

        let current = RunComparisonInput {
            run_id: curr_id,
            scenarios: vec![
                ScenarioOutcomeSummary {
                    scenario_id: "T01".to_string(),
                    status: "failed".to_string(),
                },
                ScenarioOutcomeSummary {
                    scenario_id: "T02".to_string(),
                    status: "passed".to_string(),
                },
            ],
            anomalies: vec![persistent_anomaly.clone(), regressed_anomaly.clone()],
        };

        let diff = compute_run_diff(&baseline, &current);
        assert_eq!(diff.scenario_diffs[0].scenario_id, "T01");
        assert_eq!(diff.scenario_diffs[0].change, DiffChange::Regressed);
        assert_eq!(diff.scenario_diffs[1].scenario_id, "T02");
        assert_eq!(diff.scenario_diffs[1].change, DiffChange::Fixed);
        assert_eq!(diff.newly_fixed_anomalies, vec![fixed_anomaly]);
        assert_eq!(diff.regressed_anomalies, vec![regressed_anomaly]);
        assert_eq!(diff.persistent_anomalies, vec![persistent_anomaly]);
    }

    #[test]
    fn markdown_protocol_imports_and_roundtrips_through_yaml() {
        let md = r#"
# Test Sheet

## Authentification
### T01: Connexion gérant
- [ ] Ouvrir /login
- [ ] Cliquer sur Se connecter

## Approvisionnement
### Création bon de commande
1. Ouvrir /purchases/create
2. Enregistrer le bon
"#;
        let plan = import_markdown_protocol(
            md,
            "Imported Suite",
            "https://dev.bluestocks.xyz",
            "fr",
        );
        assert_eq!(plan.scenarios.len(), 2);
        assert_eq!(plan.scenarios[0].id, "T01");
        assert_eq!(plan.scenarios[0].module, "Authentification");
        assert_eq!(plan.scenarios[0].steps.len(), 2);
        assert_eq!(plan.scenarios[1].id, "T01");
        assert_eq!(plan.scenarios[1].module, "Approvisionnement");
        assert_eq!(plan.scenarios[1].steps.len(), 2);

        let yaml = export_plan_to_yaml(&plan).unwrap();
        let reparsed = TestPlan::parse_yaml(&yaml).unwrap();
        assert_eq!(reparsed.scenarios.len(), 2);
        assert_eq!(reparsed.scenarios[1].title, "Création bon de commande");
    }
}
