# Dual Report & Sanitization Specification

RecettePilot always distinguishes between **internal engineering traces** and **stakeholder-ready Recette reports**.

---

## 1. Output A — Internal Technical Recette (`.md`)

Intended for developers and QA engineers. Includes:
- Replay variable definitions (`{{RUN_PREFIX}}`, etc.)
- Living Test Data Registry (database IDs, codes, quantities, amounts)
- Detailed scenario definitions and routes
- Summary table (`T01`..`TN`) with exact HTTP statuses (`200`, `201`, `400`, `403`, `404`)
- Step-by-step action replay logs
- Categorized anomaly list + separate change requests

---

## 2. Output B — Client-Facing Word Report (`.docx`)

Intended for project owners, clients, and non-technical stakeholders.

### Structure
1. **Cover Header & Metadata Table**: Target URL, test dates, scope (`N` scenarios), stores/environments tested, user roles covered.
2. **1. Executive Summary**:
   - 4-card KPI bar: `Total Executed`, `Passed (Conformes)`, `Anomalies Found`, `Blocking Issues`.
   - Human-written narrative summary in clear business language.
3. **2. Test Data & Final State**: Clean summary of test entities and verified final balances/stock counts.
4. **3. Detailed Results by Module**: Table per functional module (`ID`, `Scenario`, `Status`, `Results & Observations`) with color-coded status cells:
   - Green (`#E6F4EA` / `#137333`): `Conforme`
   - Amber (`#FEF7E0` / `#B06000`): `Anomalie`
   - Red (`#FCE8E6` / `#C5221F`): `Bloquant`
5. **4. Embedded Screenshots**: High-resolution PNG captures embedded directly inside `word/media/` with `Figure N — <Caption>` headings (`keep_with_next` enabled so captions never orphan).
6. **5. Anomalies Summary**: Grouped strictly by severity (`Bloquant`, `Critiques`, `Moyennes`, `UI & Ergonomie`).
7. **6. Change Requests & Business Questions**: Kept separate from technical defects so product decisions don't inflate bug counts.

---

## 3. Mandatory Sanitization Gate (`.docx` Export)

Before finalizing any `.docx` file, the exporter runs an automated text scan across all paragraphs and table cells and **fails the export** if any forbidden internal artifact appears:

- Local file URIs or OS paths (`file:///`, `C:\`, `/Users/`, `browser_evidence`, `final_step_`)
- AI/agent terminology (`agent`, `subagent`, `LLM`, `prompt`, `tool call`, `antigravity`)
- Template/replay syntax (`{{`, `}}`, `Replay`, `Navigate`, `Assert`, `Click`, `Fill`)
- Repository internals (`monorepo`, internal folder names)
