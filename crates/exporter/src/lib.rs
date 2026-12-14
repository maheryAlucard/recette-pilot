pub mod docx;
pub mod markdown;
pub mod model;

pub use docx::{validate_report_for_docx, write_client_docx};
pub use markdown::{render_technical_markdown, write_technical_markdown};
pub use model::{
    BrandingTemplate, ExportError, KpiSummary, RecetteReportData, ScenarioReportRow,
    ScenarioReportStatus, ScreenshotFigure,
};

use thiserror::Error;

const FORBIDDEN_CASE_SENSITIVE: &[&str] = &[
    "file:///",
    "C:\\",
    "/Users/",
    "browser_evidence",
    "final_step_",
    "{{",
    "}}",
    "monorepo",
];

const FORBIDDEN_CASE_INSENSITIVE: &[&str] = &[
    "subagent",
    "agent",
    "llm",
    "prompt",
    "tool call",
    "antigravity",
    "replay",
];

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("Forbidden internal token '{token}' found at byte offset {offset}")]
pub struct SanitizationViolation {
    pub token: String,
    pub offset: usize,
}

/// Enforces the mandatory `.docx` sanitization gate from `docs/report-spec.md`.
pub fn validate_docx_text(text: &str) -> Result<(), Vec<SanitizationViolation>> {
    let mut violations = Vec::new();

    for token in FORBIDDEN_CASE_SENSITIVE {
        if let Some(offset) = text.find(token) {
            violations.push(SanitizationViolation {
                token: (*token).to_string(),
                offset,
            });
        }
    }

    let lower = text.to_ascii_lowercase();
    for token in FORBIDDEN_CASE_INSENSITIVE {
        if let Some(offset) = lower.find(token) {
            // Avoid double-reporting `agent` when `subagent` already matched the exact slice.
            if *token == "agent"
                && violations
                    .iter()
                    .any(|v| v.token == "subagent" && offset == v.offset + 3)
            {
                continue;
            }
            violations.push(SanitizationViolation {
                token: (*token).to_string(),
                offset,
            });
        }
    }

    if violations.is_empty() {
        Ok(())
    } else {
        Err(violations)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_business_text_passes_sanitization_gate() {
        let text = "Module Approvisionnement : La création de la facture fournisseur a réussi (statut Conforme).";
        assert!(validate_docx_text(text).is_ok());
    }

    #[test]
    fn internal_paths_templates_and_ai_terms_fail_sanitization_gate() {
        let dirty = "Saved at C:\\temp\\browser_evidence\\final_step_01.png by LLM agent using {{RUN_PREFIX}}";
        let err = validate_docx_text(dirty).expect_err("should detect forbidden tokens");
        let tokens: Vec<&str> = err.iter().map(|v| v.token.as_str()).collect();
        assert!(tokens.contains(&"C:\\"));
        assert!(tokens.contains(&"browser_evidence"));
        assert!(tokens.contains(&"final_step_"));
        assert!(tokens.contains(&"{{"));
        assert!(tokens.contains(&"}}"));
        assert!(tokens.contains(&"llm"));
        assert!(tokens.contains(&"agent"));
    }

    // Minimal valid 1x1 transparent PNG
    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    fn sample_report(screenshot_path: std::path::PathBuf) -> RecetteReportData {
        use std::collections::BTreeMap;
        use chrono::Utc;
        use recette_core::{Anomaly, ChangeRequest, FindingSeverity, StepTrace, TestDataRegistry};
        use uuid::Uuid;

        let mut variables = BTreeMap::new();
        variables.insert("RUN_PREFIX".to_string(), "RECETTE-".to_string());

        let mut registry = TestDataRegistry::new();
        registry.register_entity(
            "Facture fournisseur",
            "107",
            Some("FI-M1-122026-00001".to_string()),
            Some("RECETTE-T08".to_string()),
            "T08",
        );
        registry.record_balance("Stock M1", "unités", 10.0, 20.0, "T08");

        RecetteReportData {
            project_name: "Bluestocks".to_string(),
            target_url: "https://dev.bluestocks.xyz".to_string(),
            environment: "staging".to_string(),
            test_date: "2026-12-14".to_string(),
            roles_covered: vec!["Gérant".to_string(), "Magasinier".to_string()],
            executive_narrative: "La campagne de recette confirme la conformité globale des flux achats et stock.".to_string(),
            variables,
            registry,
            scenarios: vec![
                ScenarioReportRow {
                    id: "T08".to_string(),
                    module: "Approvisionnement".to_string(),
                    title: "Création d'une facture fournisseur".to_string(),
                    status: ScenarioReportStatus::Conforme,
                    observations: "Facture enregistrée et stock mis à jour.".to_string(),
                    http_statuses: vec![200, 201],
                    routes: vec!["/purchases/avant-saisie/create".to_string()],
                },
                ScenarioReportRow {
                    id: "T12".to_string(),
                    module: "Ventes".to_string(),
                    title: "Validation de remise exceptionnelle".to_string(),
                    status: ScenarioReportStatus::Anomalie,
                    observations: "Message d'alerte absent lors du dépassement de seuil.".to_string(),
                    http_statuses: vec![400],
                    routes: vec!["/sales/orders/create".to_string()],
                },
            ],
            traces: vec![StepTrace {
                id: Uuid::new_v4(),
                run_id: Uuid::new_v4(),
                scenario_code: "T08".to_string(),
                step_index: 1,
                action: "navigate".to_string(),
                target: Some("/purchases/avant-saisie/create".to_string()),
                value: None,
                observed: "HTTP 200 OK".to_string(),
                status: "ok".to_string(),
                duration_ms: 145,
                created_at: Utc::now(),
            }],
            anomalies: vec![Anomaly {
                id: Uuid::new_v4(),
                run_id: Uuid::new_v4(),
                scenario_code: Some("T12".to_string()),
                severity: FindingSeverity::Medium,
                title: "Validation manquante sur remise".to_string(),
                description: "Le formulaire accepte une remise supérieure au plafond configuré.".to_string(),
                http_status: Some(400),
                route: Some("/sales/orders/create".to_string()),
                created_at: Utc::now(),
            }],
            change_requests: vec![ChangeRequest {
                id: Uuid::new_v4(),
                run_id: Uuid::new_v4(),
                scenario_code: Some("T12".to_string()),
                title: "Afficher le plafond de remise autorisé".to_string(),
                rationale: "Aide le vendeur avant la soumission.".to_string(),
                status: "proposed".to_string(),
                created_at: Utc::now(),
            }],
            screenshots: vec![ScreenshotFigure {
                caption: "Facture fournisseur validée".to_string(),
                file_path: screenshot_path,
            }],
            branding: BrandingTemplate::default(),
        }
    }

    #[test]
    fn technical_markdown_includes_variables_registry_traces_and_findings() {
        let report = sample_report(std::path::PathBuf::from("evidence/t08.png"));
        let md = render_technical_markdown(&report);
        assert!(md.contains("# Recette Technique E2E — Bluestocks"));
        assert!(md.contains("`{{RUN_PREFIX}}` | `RECETTE-`"));
        assert!(md.contains("FI-M1-122026-00001"));
        assert!(md.contains("| T08 | 1 | `navigate` |"));
        assert!(md.contains("Validation manquante sur remise"));
        assert!(md.contains("Afficher le plafond de remise autorisé"));
    }

    #[test]
    fn client_docx_exports_valid_archive_with_embedded_png() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("recettepilot_docx_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let png_path = dir.join("shot.png");
        let docx_path = dir.join("client_report.docx");
        std::fs::write(&png_path, PNG_1X1).unwrap();

        let report = sample_report(png_path.clone());
        let saved = write_client_docx(&report, &docx_path).unwrap();
        let bytes = std::fs::read(&saved).unwrap();
        assert!(bytes.len() > 200);
        assert_eq!(&bytes[..4], b"PK\x03\x04");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn client_docx_blocks_dirty_content_before_writing_file() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("recettepilot_dirty_{nanos}"));
        let docx_path = dir.join("should_not_exist.docx");

        let mut report = sample_report(std::path::PathBuf::from("unused.png"));
        report.executive_narrative =
            "Executed by LLM agent using {{RUN_PREFIX}} replay.".to_string();

        let err = write_client_docx(&report, &docx_path).unwrap_err();
        assert!(matches!(err, ExportError::SanitizationFailed(_)));
        assert!(!docx_path.exists());
    }

    #[test]
    fn client_docx_applies_branding_template() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("recettepilot_brand_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let png_path = dir.join("shot.png");
        let logo_path = dir.join("logo.png");
        let docx_path = dir.join("branded_report.docx");
        std::fs::write(&png_path, PNG_1X1).unwrap();
        std::fs::write(&logo_path, PNG_1X1).unwrap();

        let mut report = sample_report(png_path);
        report.branding = BrandingTemplate {
            logo_path: Some(logo_path),
            header_text: Some("Bluestocks — Rapport Confidentiel".to_string()),
            footer_text: Some("Page générée par RecettePilot".to_string()),
            accent_color_hex: "#0F4C81".to_string(),
        };

        let saved = write_client_docx(&report, &docx_path).unwrap();
        let bytes = std::fs::read(&saved).unwrap();
        assert_eq!(&bytes[..4], b"PK\x03\x04");

        let _ = std::fs::remove_dir_all(dir);
    }
}
