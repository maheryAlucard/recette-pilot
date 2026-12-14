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
}
