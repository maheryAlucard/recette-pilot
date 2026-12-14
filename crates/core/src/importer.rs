use std::collections::BTreeMap;

use crate::plan::{PlanError, ScenarioSpec, SuiteMeta, TestPlan};

/// Converts an existing Markdown test protocol into a structured `TestPlan`.
///
/// Recognizes `## <Module>` as the current module, `### <Title>` (optionally prefixed
/// with `T08:` / `SCEN-01 - `) as scenarios, and bullet / checkbox / numbered lines as steps.
pub fn import_markdown_protocol(
    markdown: &str,
    suite_name: &str,
    base_url: &str,
    language: &str,
) -> TestPlan {
    let mut current_module = "General".to_string();
    let mut current_scenario: Option<ScenarioSpec> = None;
    let mut scenarios: Vec<ScenarioSpec> = Vec::new();
    let mut next_auto_index = 1usize;

    for raw_line in markdown.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }

        if let Some(rest) = line.strip_prefix("## ") {
            if let Some(prev) = current_scenario.take() {
                scenarios.push(prev);
            }
            current_module = rest.trim().to_string();
            continue;
        }

        if let Some(rest) = line.strip_prefix("### ") {
            if let Some(prev) = current_scenario.take() {
                scenarios.push(prev);
            }
            let (id, title) = split_scenario_heading(rest.trim(), &mut next_auto_index);
            current_scenario = Some(ScenarioSpec {
                id,
                module: current_module.clone(),
                title,
                account: None,
                routes: Vec::new(),
                steps: Vec::new(),
                cross_checks: Vec::new(),
                capture_screenshot: true,
            });
            continue;
        }

        if let Some(step) = extract_step_text(line)
            && let Some(scen) = current_scenario.as_mut()
        {
            scen.steps.push(step);
        }
    }

    if let Some(last) = current_scenario {
        scenarios.push(last);
    }

    TestPlan {
        suite: SuiteMeta {
            name: suite_name.to_string(),
            base_url: base_url.to_string(),
            language: language.to_string(),
        },
        variables: BTreeMap::new(),
        accounts: BTreeMap::new(),
        scenarios,
    }
}

pub fn export_plan_to_yaml(plan: &TestPlan) -> Result<String, PlanError> {
    serde_yaml::to_string(plan).map_err(|e| PlanError::Yaml(e.to_string()))
}

fn split_scenario_heading(heading: &str, next_auto_index: &mut usize) -> (String, String) {
    for sep in [": ", " — ", " - "] {
        if let Some((prefix, title)) = heading.split_once(sep) {
            let trimmed_id = prefix.trim();
            if !trimmed_id.is_empty()
                && trimmed_id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                return (trimmed_id.to_string(), title.trim().to_string());
            }
        }
    }
    let id = format!("T{:02}", *next_auto_index);
    *next_auto_index += 1;
    (id, heading.to_string())
}

fn extract_step_text(line: &str) -> Option<String> {
    for prefix in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* "] {
        if let Some(rest) = line.strip_prefix(prefix) {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }

    if let Some((num_part, rest)) = line.split_once(". ")
        && !num_part.is_empty()
        && num_part.chars().all(|c| c.is_ascii_digit())
    {
        let trimmed = rest.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }

    None
}
