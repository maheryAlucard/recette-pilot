use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CreatedEntity {
    pub entity_type: String,
    pub id: String,
    pub code: Option<String>,
    pub reference: Option<String>,
    pub scenario_id: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BalanceSnapshot {
    pub label: String,
    pub unit: String,
    pub before: f64,
    pub after: f64,
    pub scenario_id: String,
}

impl BalanceSnapshot {
    pub fn delta(&self) -> f64 {
        self.after - self.before
    }
}

/// Living registry tracking created entities, document numbers, and before/after balances across scenarios.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TestDataRegistry {
    pub entities: Vec<CreatedEntity>,
    pub balances: Vec<BalanceSnapshot>,
    pub custom_vars: BTreeMap<String, String>,
}

impl TestDataRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_entity(
        &mut self,
        entity_type: impl Into<String>,
        id: impl Into<String>,
        code: Option<String>,
        reference: Option<String>,
        scenario_id: impl Into<String>,
    ) {
        self.entities.push(CreatedEntity {
            entity_type: entity_type.into(),
            id: id.into(),
            code,
            reference,
            scenario_id: scenario_id.into(),
            created_at: Utc::now(),
        });
    }

    pub fn record_balance(
        &mut self,
        label: impl Into<String>,
        unit: impl Into<String>,
        before: f64,
        after: f64,
        scenario_id: impl Into<String>,
    ) {
        self.balances.push(BalanceSnapshot {
            label: label.into(),
            unit: unit.into(),
            before,
            after,
            scenario_id: scenario_id.into(),
        });
    }

    pub fn set_var(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.custom_vars.insert(key.into(), value.into());
    }

    pub fn as_template_vars(&self) -> BTreeMap<String, String> {
        let mut vars = self.custom_vars.clone();
        for entity in &self.entities {
            let normalized_type = entity
                .entity_type
                .trim()
                .to_ascii_uppercase()
                .replace(['-', ' '], "_");
            vars.insert(format!("LAST_{normalized_type}_ID"), entity.id.clone());
            if let Some(code) = &entity.code {
                vars.insert(format!("LAST_{normalized_type}_CODE"), code.clone());
            }
        }
        vars
    }
}
