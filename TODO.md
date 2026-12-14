# RecettePilot — Development Roadmap & TODO

Phased implementation checklist to take **RecettePilot** from empty repo to a production-ready desktop QA & Recette tool.

---

## Phase 0 — Project Bootstrap

- [x] Initialize pure-Rust Cargo workspace (`Cargo.toml` + `crates/ui`, `crates/core`, `crates/browser`, `crates/orchestrator`, `crates/storage`, `crates/exporter`)
- [x] Integrate **[CPUI](https://github.com/DEEIX-AI/cpui)** (`DEEIX-AI/cpui`) into `crates/ui` as the pure-Rust, CPU-rendered native desktop shell
- [x] Install and configure **[`rust-anything`](https://github.com/erkamyaman/rust-anything)** (`cargo install rust-anything` + `rust-anything setup`) for incremental porting & parity gating
- [x] Set up SQLite (`sqlx` or `rusqlite`) with initial schema migrations:
  - [x] `projects` (base URL, naming prefix, active environment)
  - [x] `accounts` (role label, email/username, encrypted or OS-keychain password)
  - [x] `test_suites` & `scenarios`
  - [x] `runs` & `step_traces`
  - [x] `evidence_artifacts` (screenshots, videos, network logs)
  - [x] `anomalies` & `change_requests`
- [x] Build OS keychain / local encrypted storage for LLM API keys (`keyring` crate)
- [x] Create basic CPUI shell: Projects sidebar, Test Plans view, Live Runner view, Reports view, Settings (guided by `impeccable` & `emil-design-eng`)

---

## Phase 1 — Browser Driver & Evidence Engine

- [x] Choose and wire primary browser engine:
  - [x] **Option A (Recommended MVP)**: Playwright sidecar communicating over JSON-RPC stdio with Rust
  - [ ] **Option B**: Pure Rust CDP via `chromiumoxide`
- [x] Implement browser primitives exposed to the Rust orchestrator:
  - [x] `navigate(url)`
  - [x] `snapshot()` — compact interactive accessibility tree / element index + visible alerts/modals
  - [x] `click(target)`, `fill(target, value)`, `select(target, option)`, `press(key)`
  - [x] `wait_for(condition)` & `reload()`
  - [x] `screenshot(label)` — save PNG to run evidence directory
  - [x] Optional video recording per run (processed/compressed with `ffmpeg-skill`)
- [x] Implement passive telemetry collectors in the browser driver (leveraging `chrome-devtools`, `cookie-debugging`, and `a11y-debugging` patterns):
  - [x] HTTP response listener (capture all `>= 400` responses, method, URL, status, error body snippet)
  - [x] Console `error` & uncaught `pageerror` listener
  - [x] Origin / navigation tracker (`visited_origins`, `blocked_origins`)
- [x] Implement **Host-Verified Facts** accumulator in Rust (immutable record of actual URLs visited, HTTP errors observed, and screenshots written to disk)

---

## Phase 2 — AI Orchestrator (Planner -> Executor Loop)

- [x] Build Gemini API (and optional OpenAI-compatible) async client in Rust (`reqwest` + `tokio`), aligned with `gemini-api-dev` & `gemini-api-cli` best practices
- [x] Implement tool-calling executor loop:
  - [x] Pass compact `snapshot()` + scenario objective + allowed tools
  - [x] Enforce step budget, stall detection, and human-in-the-loop pause (e.g. CAPTCHA or 2FA)
  - [x] Record every tool call & observed result as a structured replayable step
- [x] Implement **Planner** stage:
  - [x] Generate structured scenario checklists from plain-English specs or existing docs
  - [x] Re-plan / diagnose on repeated step failure
  - [x] Classify findings strictly into **Blocking Bug**, **Critical Bug**, **Medium Bug**, **UI/UX Issue**, or **Change Request / Product Question**
- [x] Add live streaming events from `crates/core` to `crates/ui` via Rust async channels (`tokio::sync::mpsc`) so CPUI renders step progress, HTTP errors, and screenshots in real time

---

## Phase 3 — Test Plans, Variables, Multi-Role & Replay

- [x] Implement YAML/JSON test plan parser matching `docs/test-plan-schema.md`
- [x] Implement variable substitution (`{{RUN_PREFIX}}`, `{{MAGASIN_NAME}}`, custom run variables)
- [x] Support **Living Test Data Registry** (track created entity IDs, document numbers, before/after stock & financial balances across scenarios)
- [x] Add multi-role session switching (clean logout -> login as next role, or isolated browser contexts per role)
- [x] Implement deterministic **Replay Mode** (re-run recorded action sequences without LLM calls, falling back to AI only if a selector changed)
- [x] Add run-to-run diff view (compare scenario pass/fail status and newly fixed or regressed anomalies)
- [x] Polish CPUI workflows and stress-test edge cases (long entity names, huge trace tables, empty states) using `impeccable`, `emil-design-eng`, `apple-design`, `break-ui`, `animate`, and `remove-animations`

---

## Phase 4 — Dual Report Exporter (`.md` & `.docx`)

- [x] Implement internal technical Markdown exporter (`recette-e2e-<project>.md`) with full trace tables and evidence links
- [x] Implement client-facing Word (`.docx`) generator in Rust (`docx-rs`) following `docs/report-spec.md`:
  - [x] Cover metadata block & Executive KPI summary table (`Total`, `Conformes`, `Anomalies`, `Bloquant`)
  - [x] Test Data Registry summary table
  - [x] Module-grouped scenario results with color-coded status cells
  - [x] Embedded PNG screenshots with `Figure N` captions
  - [x] Severity-grouped Anomalies section
  - [x] Separate **Change Requests & Product Questions** section
- [x] Implement automated **Sanitization Validator** before saving `.docx` (fail if any internal path, replay token, or automation jargon appears in exported paragraphs/tables)
- [x] Audit keychain storage, SQLite queries, and `.docx` sanitization rules with `review-security` and `review-bugbot`

---

## Phase 5 — Polish, Parity Migration & Distribution

- [ ] Port Phase 1 Playwright sidecar / helper scripts to pure-Rust `chromiumoxide` with behavioral parity verified via `rust-anything go` & `rust-anything gate`
- [ ] Support importing existing Markdown/Word protocols (e.g. a colleague's `.docx`/`.pdf` test sheet) and converting them into runnable YAML scenarios
- [ ] Add configurable branding templates for `.docx` export (company logo, header/footer text, primary accent color)
- [ ] Run performance/memory profiling (`memory-leak-debugging`, `debug-optimize-lcp`) and prepare release PRs (`split-to-prs`, `autopilot`)
- [ ] Package pure-Rust release builds for Windows (`.msi`/`.exe`), macOS (`.dmg`), and Linux (`.AppImage`/`.deb`)
