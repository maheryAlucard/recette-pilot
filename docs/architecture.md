# RecettePilot — System Architecture

## 1. High-Level Design

RecettePilot separates **UI presentation**, **AI reasoning**, **browser execution**, and **ground-truth evidence verification** into distinct crate boundaries inside a pure-Rust **[CPUI](https://github.com/DEEIX-AI/cpui)** desktop application.

```mermaid
flowchart TB
    UI["CPUI Native Desktop UI (Rust, CPU-rendered)<br/>Test Plans · Live Runner · Evidence Gallery · Reports"]
    Core["RecettePilot Core (crates/core)"]
    Planner["AI Planner<br/>(Scenario Design, Triage, Synthesis)"]
    Executor["AI Executor<br/>(Fast Tool-Calling Browser Loop)"]
    Facts["Host-Verified Evidence Store<br/>(URLs, HTTP >= 400, Console, PNGs)"]
    Driver["Browser Driver<br/>(Playwright Sidecar or chromiumoxide CDP)"]
    DB["SQLite Store<br/>(Runs, Entities, Traces, Anomalies)"]
    Exporter["Report Exporter<br/>(Technical .md & Sanitized .docx)"]

    UI <-->|tokio::sync::mpsc Channels| Core
    Core --> Planner
    Core --> Executor
    Executor -->|Browser Commands| Driver
    Driver -->|Raw Page Snapshots & Telemetry| Facts
    Facts -->|Verified Observations| Core
    Core --> DB
    Core --> Exporter
```

---

## 2. Why Split Planner and Executor?

1. **Cost & Latency**: A fast model runs high-frequency UI interactions (`snapshot` -> `click` -> `fill` -> `assert`) quickly and cheaply, while a stronger model is reserved for creating test plans, diagnosing unexpected failures, and classifying anomalies.
2. **Focus & Context Hygiene**: Each scenario (`T01`, `T02`, ...) can run in a clean executor context seeded with only the scenario objective, active role, and current **Living Test Data Registry** (created IDs, document numbers, expected stock/balances).
3. **Failure Escalation**: If an executor fails twice on a step or hits a workflow deadlock, it hands control back to the Planner rather than looping blindly.

---

## 3. Host-Verified Evidence Contract

A key reliability rule in RecettePilot is that **the AI model is never trusted as the sole source of truth** for what passed or failed:

- Every browser action runs through the Rust-controlled **Browser Driver**.
- The driver independently logs:
  - `visited_origins` and route transitions
  - `http_errors`: all responses with status `>= 400` (`method`, `url`, `status`, `response_snippet`)
  - `console_errors` and uncaught `pageerror` exceptions
  - `screenshots`: SHA-256 hash + file path written directly by the host
- When generating the final report, the Rust core cross-checks scenario outcomes against the host-recorded facts (e.g., flagging unexpected `404`/`500` background calls even when the UI appeared to succeed).

---

## 4. Browser Snapshot Design

Sending full HTML DOMs to an LLM wastes tokens and breaks on complex UI frameworks. Instead, `snapshot()` returns a compact, deterministic representation:

- Current URL, page title, and active modal/drawer state
- Visible alerts/toasts (`[role="alert"]`, `.MuiAlert-root`, etc.)
- Indexed interactive elements (`[role]`, `label`, `name`, `value`, `disabled`, `required`)
- Summary of table rows / KPI cards currently visible
- New HTTP `4xx`/`5xx` and console errors since the previous action

---

## 5. Browser Engine Choice: Playwright Sidecar vs. `chromiumoxide`

| Criteria | Playwright Sidecar (JSON-RPC) | Pure Rust (`chromiumoxide`) |
| :--- | :--- | :--- |
| **Auto-waiting & stability** | Built-in actionability checks (visible, enabled, stable) | Must be hand-built over raw CDP |
| **Video & trace capture** | Native `recordVideo` & `.zip` trace | Manual frame capture / custom tooling |
| **Binary packaging** | Bundles Node/Playwright sidecar or uses system browser | Single pure-Rust binary |
| **Recommendation** | **Recommended for Phase 1 MVP** | Optional Phase 5 pure-Rust backend |

When migrating from the Phase 1 Playwright sidecar (or any non-Rust helper scripts) to pure-Rust `chromiumoxide`, use **[`erkamyaman/rust-anything`](https://github.com/erkamyaman/rust-anything)** (`rust-anything go -- <command>` and `rust-anything gate`) to record baseline snapshots/telemetry and enforce behavioral parity across every ported browser primitive.
