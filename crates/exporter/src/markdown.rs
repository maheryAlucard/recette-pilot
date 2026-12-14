use std::fmt::Write;
use std::path::{Path, PathBuf};

use crate::model::{ExportError, RecetteReportData};

pub fn render_technical_markdown(data: &RecetteReportData) -> String {
    let mut out = String::new();
    let kpi = data.kpi_summary();

    let _ = writeln!(out, "# Recette Technique E2E — {}\n", data.project_name);
    let _ = writeln!(out, "- **Target URL**: `{}`", data.target_url);
    let _ = writeln!(out, "- **Environment**: `{}`", data.environment);
    let _ = writeln!(out, "- **Date**: {}", data.test_date);
    let _ = writeln!(out, "- **Roles Covered**: {}", data.roles_covered.join(", "));
    let _ = writeln!(
        out,
        "- **KPI**: Total={} | Conformes={} | Anomalies={} | Bloquant={}\n",
        kpi.total, kpi.conformes, kpi.anomalies, kpi.bloquant
    );

    let _ = writeln!(out, "## Replay Variables\n");
    if data.variables.is_empty() {
        let _ = writeln!(out, "_No replay variables recorded._\n");
    } else {
        let _ = writeln!(out, "| Variable | Value |");
        let _ = writeln!(out, "| --- | --- |");
        for (k, v) in &data.variables {
            let _ = writeln!(out, "| `{{{{{k}}}}}` | `{v}` |");
        }
        let _ = writeln!(out);
    }

    let _ = writeln!(out, "## Living Test Data Registry\n");
    if data.registry.entities.is_empty() {
        let _ = writeln!(out, "_No entities registered._\n");
    } else {
        let _ = writeln!(out, "| Type | ID | Code | Reference | Scenario |");
        let _ = writeln!(out, "| --- | --- | --- | --- | --- |");
        for ent in &data.registry.entities {
            let _ = writeln!(
                out,
                "| {} | `{}` | {} | {} | {} |",
                ent.entity_type,
                ent.id,
                ent.code.as_deref().unwrap_or("-"),
                ent.reference.as_deref().unwrap_or("-"),
                ent.scenario_id
            );
        }
        let _ = writeln!(out);
    }

    if !data.registry.balances.is_empty() {
        let _ = writeln!(out, "### Balances & Stock Deltas\n");
        let _ = writeln!(out, "| Label | Unit | Before | After | Delta | Scenario |");
        let _ = writeln!(out, "| --- | --- | ---: | ---: | ---: | --- |");
        for bal in &data.registry.balances {
            let _ = writeln!(
                out,
                "| {} | {} | {:.2} | {:.2} | {:+.2} | {} |",
                bal.label,
                bal.unit,
                bal.before,
                bal.after,
                bal.delta(),
                bal.scenario_id
            );
        }
        let _ = writeln!(out);
    }

    let _ = writeln!(out, "## Scenario Summary\n");
    let _ = writeln!(
        out,
        "| ID | Module | Scenario | Status | HTTP Statuses | Routes | Observations |"
    );
    let _ = writeln!(out, "| --- | --- | --- | --- | --- | --- | --- |");
    for row in &data.scenarios {
        let statuses = if row.http_statuses.is_empty() {
            "-".to_string()
        } else {
            row.http_statuses
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let routes = if row.routes.is_empty() {
            "-".to_string()
        } else {
            row.routes.join(", ")
        };
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} |",
            row.id,
            row.module,
            row.title,
            row.status.label(),
            statuses,
            routes,
            row.observations.replace('\n', " ")
        );
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "## Step-by-Step Replay Trace\n");
    if data.traces.is_empty() {
        let _ = writeln!(out, "_No step traces recorded._\n");
    } else {
        let _ = writeln!(
            out,
            "| Scenario | Step | Action | Target | Value | Status | Duration (ms) | Observed |"
        );
        let _ = writeln!(out, "| --- | ---: | --- | --- | --- | --- | ---: | --- |");
        for trace in &data.traces {
            let _ = writeln!(
                out,
                "| {} | {} | `{}` | {} | {} | {} | {} | {} |",
                trace.scenario_code,
                trace.step_index,
                trace.action,
                trace.target.as_deref().unwrap_or("-"),
                trace.value.as_deref().unwrap_or("-"),
                trace.status,
                trace.duration_ms,
                trace.observed.replace('\n', " ")
            );
        }
        let _ = writeln!(out);
    }

    let _ = writeln!(out, "## Evidence Screenshots\n");
    if data.screenshots.is_empty() {
        let _ = writeln!(out, "_No screenshots attached._\n");
    } else {
        for (idx, fig) in data.screenshots.iter().enumerate() {
            let _ = writeln!(
                out,
                "- **Figure {}**: {} (`{}`)",
                idx + 1,
                fig.caption,
                fig.file_path.display()
            );
        }
        let _ = writeln!(out);
    }

    let _ = writeln!(out, "## Anomalies\n");
    if data.anomalies.is_empty() {
        let _ = writeln!(out, "_No anomalies detected._\n");
    } else {
        for anom in &data.anomalies {
            let _ = writeln!(
                out,
                "- **[{}]** {} — {} (route: `{}`, http: `{}`)",
                anom.severity.as_str(),
                anom.title,
                anom.description,
                anom.route.as_deref().unwrap_or("-"),
                anom.http_status
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "-".to_string())
            );
        }
        let _ = writeln!(out);
    }

    let _ = writeln!(out, "## Change Requests & Product Questions\n");
    if data.change_requests.is_empty() {
        let _ = writeln!(out, "_None._\n");
    } else {
        for cr in &data.change_requests {
            let _ = writeln!(
                out,
                "- **{}** ({}): {}",
                cr.title, cr.status, cr.rationale
            );
        }
        let _ = writeln!(out);
    }

    out
}

pub fn write_technical_markdown(
    data: &RecetteReportData,
    output_path: &Path,
) -> Result<PathBuf, ExportError> {
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| ExportError::Io(e.to_string()))?;
    }
    let content = render_technical_markdown(data);
    std::fs::write(output_path, content).map_err(|e| ExportError::Io(e.to_string()))?;
    Ok(output_path.to_path_buf())
}
