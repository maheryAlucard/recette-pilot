use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::FindingSeverity;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScenarioOutcomeSummary {
    pub scenario_id: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnomalyFingerprint {
    pub title: String,
    pub route: Option<String>,
    pub http_status: Option<u16>,
    pub severity: FindingSeverity,
}

impl AnomalyFingerprint {
    fn key(&self) -> (String, Option<String>, Option<u16>) {
        (
            self.title.trim().to_ascii_lowercase(),
            self.route.as_ref().map(|r| r.trim().to_string()),
            self.http_status,
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunComparisonInput {
    pub run_id: Uuid,
    pub scenarios: Vec<ScenarioOutcomeSummary>,
    pub anomalies: Vec<AnomalyFingerprint>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiffChange {
    Regressed,
    Fixed,
    Unchanged,
    Added,
    Removed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScenarioDiff {
    pub scenario_id: String,
    pub baseline_status: Option<String>,
    pub current_status: Option<String>,
    pub change: DiffChange,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RunDiff {
    pub baseline_run_id: Uuid,
    pub current_run_id: Uuid,
    pub scenario_diffs: Vec<ScenarioDiff>,
    pub newly_fixed_anomalies: Vec<AnomalyFingerprint>,
    pub regressed_anomalies: Vec<AnomalyFingerprint>,
    pub persistent_anomalies: Vec<AnomalyFingerprint>,
}

fn is_passing_status(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "passed" | "pass" | "ok" | "conforme"
    )
}

pub fn compute_run_diff(baseline: &RunComparisonInput, current: &RunComparisonInput) -> RunDiff {
    let base_map: BTreeMap<String, String> = baseline
        .scenarios
        .iter()
        .map(|s| (s.scenario_id.clone(), s.status.clone()))
        .collect();
    let curr_map: BTreeMap<String, String> = current
        .scenarios
        .iter()
        .map(|s| (s.scenario_id.clone(), s.status.clone()))
        .collect();

    let mut all_ids: BTreeSet<String> = BTreeSet::new();
    all_ids.extend(base_map.keys().cloned());
    all_ids.extend(curr_map.keys().cloned());

    let mut scenario_diffs = Vec::with_capacity(all_ids.len());
    for id in all_ids {
        let base_status = base_map.get(&id).cloned();
        let curr_status = curr_map.get(&id).cloned();
        let change = match (&base_status, &curr_status) {
            (None, Some(_)) => DiffChange::Added,
            (Some(_), None) => DiffChange::Removed,
            (Some(b), Some(c)) => {
                let b_pass = is_passing_status(b);
                let c_pass = is_passing_status(c);
                if b_pass && !c_pass {
                    DiffChange::Regressed
                } else if !b_pass && c_pass {
                    DiffChange::Fixed
                } else {
                    DiffChange::Unchanged
                }
            }
            (None, None) => DiffChange::Unchanged,
        };
        scenario_diffs.push(ScenarioDiff {
            scenario_id: id,
            baseline_status: base_status,
            current_status: curr_status,
            change,
        });
    }

    let base_keys: BTreeSet<(String, Option<String>, Option<u16>)> =
        baseline.anomalies.iter().map(|a| a.key()).collect();
    let curr_keys: BTreeSet<(String, Option<String>, Option<u16>)> =
        current.anomalies.iter().map(|a| a.key()).collect();

    let newly_fixed_anomalies = baseline
        .anomalies
        .iter()
        .filter(|a| !curr_keys.contains(&a.key()))
        .cloned()
        .collect();
    let regressed_anomalies = current
        .anomalies
        .iter()
        .filter(|a| !base_keys.contains(&a.key()))
        .cloned()
        .collect();
    let persistent_anomalies = current
        .anomalies
        .iter()
        .filter(|a| base_keys.contains(&a.key()))
        .cloned()
        .collect();

    RunDiff {
        baseline_run_id: baseline.run_id,
        current_run_id: current.run_id,
        scenario_diffs,
        newly_fixed_anomalies,
        regressed_anomalies,
        persistent_anomalies,
    }
}
