# RecettePilot

**RecettePilot** is a pure-Rust desktop application (built on **[CPUI](https://github.com/DEEIX-AI/cpui)**) for AI-assisted end-to-end (E2E) functional testing, live browser execution, multi-role RBAC verification, and automated generation of stakeholder-ready Recette reports (`.docx` and `.md`).

It replicates the complete **Planner -> Executor -> Host-Verified Evidence -> Clean Report** workflow in a standalone, local-first desktop app you can reuse across any web project.

---

## Core Capabilities

- **Live Browser Automation & Inspection**: Drives Chromium via a Playwright sidecar or pure Rust CDP (`chromiumoxide`), capturing interactive element snapshots, screenshots, and video recordings.
- **Automatic Network & Console Telemetry**: Intercepts every `4xx`/`5xx` HTTP response, failed request, and browser console/page error during each scenario.
- **Planner -> Executor AI Orchestration**:
  - A **Planner** model structures test plans from requirements, reviews failures, and synthesizes findings.
  - A fast **Executor** model drives browser actions (`navigate`, `click`, `fill`, `select`, `assert`, `screenshot`) in a tool-calling loop.
- **Host-Verified Evidence Contract**: The Rust backend independently records ground-truth facts (visited origins, HTTP status codes, timestamps, screenshot hashes/paths) so reports never rely purely on LLM claims.
- **Multi-Role & Multi-Tenant Testing**: Built-in credential switching (`Gérant`, `Magasinier`, `Caissière`, `Super Admin`, etc.) and isolated test-data prefixing (`{{RUN_PREFIX}}`, e.g. `RECETTE-`).
- **Replayable Test Plans & Run Diffing**: YAML/JSON test plans with symbolic variables and action traces for deterministic regression re-runs.
- **Dual Reporting (Internal vs. Client-Ready)**:
  - **Technical Recette (`.md`)**: Full replay trace, API statuses, entity IDs, and diagnostic notes.
  - **Client-Facing Report (`.docx`)**: Clean, human-written Word document with KPIs, embedded screenshots, severity-ranked anomalies, and a separate *Change Requests / Product Questions* section—with zero internal automation jargon.

---

## Getting Started & Running the App

### Prerequisites
- **Rust 1.89+** (`rustup`)
- **Node.js 18+** (for the Playwright browser sidecar in `sidecar/`)
- **FFmpeg** on `PATH` *(optional, for compressing recorded run videos to `.mp4`)*

### 1. Install Playwright Sidecar Dependencies

```bash
cd sidecar
npm install
npx playwright install chromium
cd ..
```

### 2. Run the Desktop App (Development)

```bash
cargo run -p recette-ui
```

### 3. Build & Run the Release Binary

```bash
cargo build --release -p recette-ui
# Windows: .\target\release\recettepilot.exe
# macOS / Linux: ./target/release/recettepilot
```

### 4. Configure API Keys & Your First Project
1. Open **Settings**, choose **Gemini API** or **OpenAI-Compatible**, and save your API key (stored securely in your OS keychain).
2. Open **Projects** to create your target project (`base_url`, `run_prefix`, active environment).
3. Open **Test Plans** to paste, parse, and materialize a YAML or JSON test plan.

### 5. Run the Workspace Test Suite

```bash
cargo test --workspace
```

---

## Tech Stack

| Layer | Technology |
| :--- | :--- |
| **Desktop Shell** | **[CPUI](https://github.com/DEEIX-AI/cpui)** (Pure-Rust, CPU-rendered native UI, ~28 MB RAM, 40+ widgets) |
| **Browser Driver** | Playwright sidecar (Node/Bun) or `chromiumoxide` (Rust CDP) |
| **Parity & Migration** | **[`rust-anything`](https://github.com/erkamyaman/rust-anything)** (`rust-anything gate` for migrating sidecars/helpers to pure Rust) |
| **AI Orchestration** | Rust (`reqwest` + `tokio`) + Gemini API (or OpenAI-compatible tool-calling) |
| **Persistence** | SQLite (`sqlx` / `rusqlite`) for runs, traces, entities, and settings |
| **Document Export** | `docx-rs` (Word `.docx`) + Markdown/HTML templates |

---

## Repository Structure

```text
RecettePilot/
├── README.md                 # Project overview & stack
├── TODO.md                   # Phased development checklist
├── Cargo.toml                # Pure-Rust Cargo workspace root
├── docs/
│   ├── architecture.md       # System architecture, async channels, and Planner/Executor loop
│   ├── test-plan-schema.md   # YAML schema for test suites, variables, roles & traces
│   ├── report-spec.md        # Technical Markdown vs sanitized Word (.docx) spec
│   └── skills-and-tooling.md # CPUI, rust-anything, and installed skills matrix
├── crates/
│   ├── ui/                   # CPUI native desktop UI (runner, live view, trace & gallery)
│   ├── core/                 # Domain models, host-verified evidence store, app state
│   ├── browser/              # Browser driver abstraction (Playwright JSON-RPC / chromiumoxide)
│   ├── orchestrator/         # Planner -> Executor AI loop (Gemini API)
│   ├── storage/              # SQLite persistence & OS keychain secrets
│   └── exporter/             # Technical .md & sanitized .docx report generator
└── sidecar/                  # Optional Phase 1 Playwright driver (migrated via rust-anything)
```

---

## Documentation

- [Development Roadmap & Checklist](TODO.md)
- [System Architecture](docs/architecture.md)
- [Test Plan & Replay Schema](docs/test-plan-schema.md)
- [Report & Sanitization Specification](docs/report-spec.md)
- [Skills & Tooling Matrix](docs/skills-and-tooling.md)
