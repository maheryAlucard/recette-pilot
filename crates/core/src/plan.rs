use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlanError {
    #[error("YAML parse error: {0}")]
    Yaml(String),
    #[error("JSON parse error: {0}")]
    Json(String),
    #[error("Test plan is empty")]
    EmptyPlan,
}

fn default_lang() -> String {
    "en".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SuiteMeta {
    pub name: String,
    pub base_url: String,
    #[serde(default = "default_lang")]
    pub language: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountSpec {
    pub role: String,
    pub email: String,
    #[serde(default)]
    pub login_mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScenarioSpec {
    pub id: String,
    pub module: String,
    pub title: String,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub routes: Vec<String>,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub cross_checks: Vec<String>,
    #[serde(default)]
    pub capture_screenshot: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TestPlan {
    pub suite: SuiteMeta,
    #[serde(default)]
    pub variables: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub accounts: BTreeMap<String, AccountSpec>,
    #[serde(default)]
    pub scenarios: Vec<ScenarioSpec>,
}

impl TestPlan {
    pub fn parse_yaml(input: &str) -> Result<Self, PlanError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(PlanError::EmptyPlan);
        }
        serde_yaml::from_str::<Self>(trimmed).map_err(|e| PlanError::Yaml(e.to_string()))
    }

    pub fn parse_json(input: &str) -> Result<Self, PlanError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(PlanError::EmptyPlan);
        }
        serde_json::from_str::<Self>(trimmed).map_err(|e| PlanError::Json(e.to_string()))
    }

    pub fn parse_auto(input: &str) -> Result<Self, PlanError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(PlanError::EmptyPlan);
        }
        if trimmed.starts_with('{') {
            Self::parse_json(trimmed)
        } else {
            Self::parse_yaml(trimmed)
        }
    }

    pub fn to_yaml(&self) -> Result<String, PlanError> {
        serde_yaml::to_string(self).map_err(|e| PlanError::Yaml(e.to_string()))
    }

    pub fn resolve_variables(&self, overrides: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut resolved = BTreeMap::new();
        for (key, value) in &self.variables {
            resolved.insert(key.clone(), json_value_to_string(value));
        }
        for (key, value) in overrides {
            resolved.insert(key.clone(), value.clone());
        }

        // Iteratively resolve nested {{VAR}} references (up to 8 passes).
        for _ in 0..8 {
            let snapshot = resolved.clone();
            let mut changed = false;
            for val in resolved.values_mut() {
                let next = substitute_template(val, &snapshot);
                if &next != val {
                    *val = next;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        resolved
    }

    pub fn materialize(&self, overrides: &BTreeMap<String, String>) -> TestPlan {
        let vars = self.resolve_variables(overrides);
        let mut out = self.clone();
        out.suite.base_url = substitute_template(&self.suite.base_url, &vars);
        out.variables = vars
            .iter()
            .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
            .collect();
        out.scenarios = self
            .scenarios
            .iter()
            .map(|s| ScenarioSpec {
                id: s.id.clone(),
                module: s.module.clone(),
                title: substitute_template(&s.title, &vars),
                account: s.account.clone(),
                routes: s
                    .routes
                    .iter()
                    .map(|r| substitute_template(r, &vars))
                    .collect(),
                steps: s
                    .steps
                    .iter()
                    .map(|st| substitute_template(st, &vars))
                    .collect(),
                cross_checks: s
                    .cross_checks
                    .iter()
                    .map(|cc| substitute_template(cc, &vars))
                    .collect(),
                capture_screenshot: s.capture_screenshot,
            })
            .collect();
        out
    }
}

pub fn substitute_template(input: &str, vars: &BTreeMap<String, String>) -> String {
    let mut output = input.to_string();
    for (key, value) in vars {
        let token = format!("{{{{{key}}}}}");
        if output.contains(&token) {
            output = output.replace(&token, value);
        }
    }
    output
}

fn json_value_to_string(val: &serde_json::Value) -> String {
    match val {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_yaml_round_trips_through_parse_yaml() {
        let mut variables = BTreeMap::new();
        variables.insert("RUN_PREFIX".to_string(), serde_json::json!("RECETTE-"));

        let mut accounts = BTreeMap::new();
        accounts.insert(
            "admin".to_string(),
            AccountSpec {
                role: "Admin".to_string(),
                email: "admin@example.test".to_string(),
                login_mode: "form".to_string(),
            },
        );

        let plan = TestPlan {
            suite: SuiteMeta {
                name: "Smoke Suite".to_string(),
                base_url: "https://example.test".to_string(),
                language: "en".to_string(),
            },
            variables,
            accounts,
            scenarios: vec![ScenarioSpec {
                id: "SC-01".to_string(),
                module: "Auth".to_string(),
                title: "Sign in with {{RUN_PREFIX}}user".to_string(),
                account: Some("admin".to_string()),
                routes: vec!["/login".to_string()],
                steps: vec!["Fill credentials".to_string(), "Submit form".to_string()],
                cross_checks: vec!["Dashboard renders".to_string()],
                capture_screenshot: true,
            }],
        };

        let yaml = plan.to_yaml().expect("serialize plan to YAML");
        let reparsed = TestPlan::parse_yaml(&yaml).expect("parse serialized YAML");
        assert_eq!(reparsed, plan);
    }
}
