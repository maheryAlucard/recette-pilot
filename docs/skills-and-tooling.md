# Skills & Tooling Matrix

This document maps the external Rust tools/frameworks and the locally installed Agent Skills used to design, build, test, harden, and ship **RecettePilot**.

---

## 1. Core External Frameworks & Tools (Setup Required)

> [!NOTE]
> Neither `cpui` nor `rust-anything` was detected in the local environment (`~/.gemini/config/skills`, `~/.agents/skills`, or system `PATH`). Install/configure them before starting Phase 0 implementation.

### `DEEIX-AI/cpui` — Pure-Rust Native Desktop UI
- **Repository**: <https://github.com/DEEIX-AI/cpui>
- **Role in RecettePilot**: Replaces Tauri v2 + React/TypeScript as the native desktop UI layer (`crates/ui`).
- **Why CPUI**:
  - **Pure Rust, CPU-rendered**: No WebView, no Node/Vite frontend bundle, and no GPU acceleration requirement.
  - **Lightweight**: ~28 MB memory footprint for an 800×600 window.
  - **Cross-platform**: Supports Windows, macOS, and Linux with 40+ built-in widgets.
- **Integration**: Add `cpui` as a dependency in `crates/ui/Cargo.toml` (git/path dependency from `DEEIX-AI/cpui`) and connect it to `crates/core` via `tokio::sync::mpsc` event channels.

### `erkamyaman/rust-anything` — Incremental Rust Porting & Parity Gate
- **Repository**: <https://github.com/erkamyaman/rust-anything>
- **Role in RecettePilot**: Local CLI & AI coding agent skill for incrementally porting non-Rust scripts/sidecars (e.g., the Phase 1 Playwright Node/Bun sidecar or external helper scripts) into pure Rust with deterministic behavioral parity checks.
- **Setup Commands**:
  ```bash
  # Install via Cargo (or npm install -g rust-anything)
  cargo install rust-anything

  # Configure coding agent integration
  rust-anything setup

  # Record baseline behavior & validate parity during migration
  rust-anything go -- <command>
  rust-anything gate
  ```

---

## 2. Installed Skills Matrix by Development Phase

| Phase | Area | Installed Skills | Purpose in RecettePilot |
| :--- | :--- | :--- | :--- |
| **Phase 0** | Bootstrap & Architecture | `rust-anything` *(external)*, `cpui` *(external)* | Set up the pure-Rust Cargo workspace, CPUI native desktop shell, and parity-gate workflow. |
| **Phase 1** | Browser Driver, Telemetry & Video | `chrome-devtools`, `cookie-debugging`, `a11y-debugging`, `ffmpeg-skill` | Inspect live DOM/network/cookies/auth flows, audit accessibility states during snapshot extraction, and process/compress run video recordings via FFmpeg. |
| **Phase 2** | AI Orchestrator (Planner -> Executor) | `gemini-api-dev`, `gemini-api-cli` | Implement async Gemini API tool-calling loops, structured outputs, calibrated pass/fail decisions, and CLI prototyping. |
| **Phase 3** | CPUI Interface, Design & Stress-Testing | `impeccable`, `emil-design-eng`, `apple-design`, `break-ui`, `animate`, `remove-animations` | Shape UI hierarchy/polish, craft restrained motion (or strip unnecessary animations on high-frequency runner views), and stress-test UI layouts with worst-case scenario/anomaly data. |
| **Phase 4** | Security, Sanitization & Code Quality | `review-security`, `review-bugbot` | Audit OS keychain credential handling, SQLite storage, `.docx` sanitization gate rules, and diff correctness. |
| **Phase 5** | Performance, Diagnostics & Release | `memory-leak-debugging`, `debug-optimize-lcp`, `split-to-prs`, `autopilot` | Diagnose target app or driver memory/LCP issues during E2E runs, split large feature drops into reviewable PRs, and keep PRs merge-ready. |
