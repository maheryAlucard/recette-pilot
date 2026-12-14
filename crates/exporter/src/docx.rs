use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};

use docx_rs::{Docx, Paragraph, Pic, Run, Shading, Table, TableCell, TableRow};
use recette_core::{Anomaly, FindingSeverity};

use crate::model::{ExportError, RecetteReportData, ScenarioReportRow};
use crate::{SanitizationViolation, validate_docx_text};

/// Collects every stakeholder-visible string and validates it against the sanitization gate
/// before any `.docx` file is created or written.
pub fn validate_report_for_docx(data: &RecetteReportData) -> Result<(), ExportError> {
    let mut texts: Vec<&str> = Vec::new();
    texts.push(&data.project_name);
    texts.push(&data.target_url);
    texts.push(&data.environment);
    texts.push(&data.test_date);
    texts.push(&data.executive_narrative);
    for role in &data.roles_covered {
        texts.push(role);
    }
    for ent in &data.registry.entities {
        texts.push(&ent.entity_type);
        texts.push(&ent.id);
        if let Some(code) = &ent.code {
            texts.push(code);
        }
        if let Some(reference) = &ent.reference {
            texts.push(reference);
        }
    }
    for bal in &data.registry.balances {
        texts.push(&bal.label);
        texts.push(&bal.unit);
    }
    for scen in &data.scenarios {
        texts.push(&scen.id);
        texts.push(&scen.module);
        texts.push(&scen.title);
        texts.push(&scen.observations);
    }
    for fig in &data.screenshots {
        texts.push(&fig.caption);
    }
    for anom in &data.anomalies {
        texts.push(&anom.title);
        texts.push(&anom.description);
        if let Some(route) = &anom.route {
            texts.push(route);
        }
    }
    for cr in &data.change_requests {
        texts.push(&cr.title);
        texts.push(&cr.rationale);
        texts.push(&cr.status);
    }

    let mut violations: Vec<SanitizationViolation> = Vec::new();
    for text in texts {
        if let Err(mut found) = validate_docx_text(text) {
            violations.append(&mut found);
        }
    }

    if violations.is_empty() {
        Ok(())
    } else {
        Err(ExportError::SanitizationFailed(violations))
    }
}

pub fn write_client_docx(
    data: &RecetteReportData,
    output_path: &Path,
) -> Result<PathBuf, ExportError> {
    // Enforce sanitization BEFORE creating or writing any output file.
    validate_report_for_docx(data)?;

    let kpi = data.kpi_summary();
    let mut docx = Docx::new();

    // Cover Header
    docx = docx.add_paragraph(heading_paragraph(
        &format!("Rapport de Recette — {}", data.project_name),
        36,
    ));
    docx = docx.add_paragraph(body_paragraph(&format!(
        "URL cible : {} | Environnement : {} | Date : {}",
        data.target_url, data.environment, data.test_date
    )));

    // Cover Metadata Table
    let meta_table = Table::new(vec![
        table_header_row(&["Paramètre", "Valeur"]),
        table_text_row(&["Projet", &data.project_name]),
        table_text_row(&["URL cible", &data.target_url]),
        table_text_row(&["Environnement", &data.environment]),
        table_text_row(&["Date d'exécution", &data.test_date]),
        table_text_row(&["Périmètre", &format!("{} scénarios", kpi.total)]),
        table_text_row(&["Rôles couverts", &data.roles_covered.join(", ")]),
    ]);
    docx = docx.add_table(meta_table);

    // 1. Executive Summary
    docx = docx.add_paragraph(heading_paragraph("1. Synthèse exécutive", 28));
    let kpi_table = Table::new(vec![
        table_header_row(&["Total exécutés", "Conformes", "Anomalies", "Bloquants"]),
        TableRow::new(vec![
            shaded_cell(&kpi.total.to_string(), "F1F3F4", "202124"),
            shaded_cell(&kpi.conformes.to_string(), "E6F4EA", "137333"),
            shaded_cell(&kpi.anomalies.to_string(), "FEF7E0", "B06000"),
            shaded_cell(&kpi.bloquant.to_string(), "FCE8E6", "C5221F"),
        ]),
    ]);
    docx = docx.add_table(kpi_table);
    docx = docx.add_paragraph(body_paragraph(&data.executive_narrative));

    // 2. Test Data & Final State
    docx = docx.add_paragraph(heading_paragraph("2. Données de test & État final", 28));
    if data.registry.entities.is_empty() && data.registry.balances.is_empty() {
        docx = docx.add_paragraph(body_paragraph(
            "Aucune donnée de référence enregistrée sur cette session.",
        ));
    } else {
        if !data.registry.entities.is_empty() {
            let mut entity_rows = vec![table_header_row(&["Type", "Identifiant", "Code", "Référence"])];
            for ent in &data.registry.entities {
                entity_rows.push(table_text_row(&[
                    &ent.entity_type,
                    &ent.id,
                    ent.code.as_deref().unwrap_or("-"),
                    ent.reference.as_deref().unwrap_or("-"),
                ]));
            }
            docx = docx.add_table(Table::new(entity_rows));
        }

        if !data.registry.balances.is_empty() {
            let mut bal_rows = vec![table_header_row(&[
                "Indicateur",
                "Unité",
                "Avant",
                "Après",
                "Variation",
            ])];
            for bal in &data.registry.balances {
                bal_rows.push(table_text_row(&[
                    &bal.label,
                    &bal.unit,
                    &format!("{:.2}", bal.before),
                    &format!("{:.2}", bal.after),
                    &format!("{:+.2}", bal.delta()),
                ]));
            }
            docx = docx.add_table(Table::new(bal_rows));
        }
    }

    // 3. Detailed Results by Module
    docx = docx.add_paragraph(heading_paragraph("3. Résultats détaillés par module", 28));
    let mut grouped: BTreeMap<&str, Vec<&ScenarioReportRow>> = BTreeMap::new();
    for scen in &data.scenarios {
        grouped.entry(scen.module.as_str()).or_default().push(scen);
    }

    for (module_name, rows) in grouped {
        docx = docx.add_paragraph(heading_paragraph(module_name, 24));
        let mut table_rows = vec![table_header_row(&[
            "ID",
            "Scénario",
            "Statut",
            "Résultats & Observations",
        ])];
        for row in rows {
            table_rows.push(TableRow::new(vec![
                plain_cell(&row.id),
                plain_cell(&row.title),
                shaded_cell(
                    row.status.label(),
                    row.status.fill_hex(),
                    row.status.text_hex(),
                ),
                plain_cell(&row.observations),
            ]));
        }
        docx = docx.add_table(Table::new(table_rows));
    }

    // 4. Embedded Screenshots
    docx = docx.add_paragraph(heading_paragraph("4. Captures d'écran justificatives", 28));
    if data.screenshots.is_empty() {
        docx = docx.add_paragraph(body_paragraph("Aucune capture jointe."));
    } else {
        for (idx, fig) in data.screenshots.iter().enumerate() {
            let caption = format!("Figure {} — {}", idx + 1, fig.caption);
            docx = docx.add_paragraph(
                Paragraph::new()
                    .add_run(Run::new().add_text(caption).bold())
                    .keep_next(true),
            );
            let bytes = std::fs::read(&fig.file_path).map_err(|e| {
                ExportError::Io(format!(
                    "Failed to read screenshot '{}': {e}",
                    fig.file_path.display()
                ))
            })?;
            let pic = Pic::new(&bytes);
            docx = docx.add_paragraph(Paragraph::new().add_run(Run::new().add_image(pic)));
        }
    }

    // 5. Anomalies Summary grouped by severity
    docx = docx.add_paragraph(heading_paragraph("5. Synthèse des anomalies", 28));
    let severity_groups = [
        (FindingSeverity::Blocking, "Bloquant"),
        (FindingSeverity::Critical, "Critiques"),
        (FindingSeverity::Medium, "Moyennes"),
        (FindingSeverity::UiUx, "UI & Ergonomie"),
    ];
    if data.anomalies.is_empty() {
        docx = docx.add_paragraph(body_paragraph("Aucune anomalie détectée."));
    } else {
        for (sev, heading) in severity_groups {
            let matching: Vec<&Anomaly> = data
                .anomalies
                .iter()
                .filter(|a| a.severity == sev)
                .collect();
            if !matching.is_empty() {
                docx = docx.add_paragraph(heading_paragraph(heading, 24));
                for anom in matching {
                    docx = docx.add_paragraph(body_paragraph(&format!(
                        "• {} — {}",
                        anom.title, anom.description
                    )));
                }
            }
        }
    }

    // 6. Change Requests & Business Questions
    docx = docx.add_paragraph(heading_paragraph(
        "6. Demandes d'évolution & Questions métier",
        28,
    ));
    if data.change_requests.is_empty() {
        docx = docx.add_paragraph(body_paragraph("Aucune demande d'évolution enregistrée."));
    } else {
        for cr in &data.change_requests {
            docx = docx.add_paragraph(body_paragraph(&format!(
                "• {} ({}) : {}",
                cr.title, cr.status, cr.rationale
            )));
        }
    }

    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| ExportError::Io(e.to_string()))?;
    }

    let file = File::create(output_path).map_err(|e| ExportError::Io(e.to_string()))?;
    docx.build()
        .pack(file)
        .map_err(|e| ExportError::Docx(e.to_string()))?;

    Ok(output_path.to_path_buf())
}

fn heading_paragraph(text: &str, size_half_pt: usize) -> Paragraph {
    Paragraph::new()
        .add_run(Run::new().add_text(text).bold().size(size_half_pt))
        .keep_next(true)
}

fn body_paragraph(text: &str) -> Paragraph {
    Paragraph::new().add_run(Run::new().add_text(text))
}

fn plain_cell(text: &str) -> TableCell {
    TableCell::new().add_paragraph(Paragraph::new().add_run(Run::new().add_text(text)))
}

fn shaded_cell(text: &str, fill_hex: &str, text_hex: &str) -> TableCell {
    TableCell::new()
        .shading(Shading::new().fill(fill_hex))
        .add_paragraph(
            Paragraph::new().add_run(Run::new().add_text(text).bold().color(text_hex)),
        )
}

fn table_header_row(cols: &[&str]) -> TableRow {
    TableRow::new(
        cols.iter()
            .map(|col| shaded_cell(col, "E8EAED", "202124"))
            .collect(),
    )
}

fn table_text_row(cols: &[&str]) -> TableRow {
    TableRow::new(cols.iter().map(|col| plain_cell(col)).collect())
}
