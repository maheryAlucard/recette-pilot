use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use chrono::{DateTime, Utc};
use recette_core::{HostVerifiedFacts, HttpErrorFact};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::facts::{HostFactsAccumulator, VerifiedScreenshot};
use crate::{BrowserDriver, BrowserError, PageSnapshot};

#[derive(Debug, Clone)]
pub struct SidecarConfig {
    pub node_binary: String,
    pub script_path: PathBuf,
    pub evidence_dir: PathBuf,
    pub headless: bool,
    pub record_video: bool,
    pub allowed_origins: Vec<String>,
    pub action_timeout_ms: u64,
}

impl SidecarConfig {
    pub fn new(script_path: impl Into<PathBuf>, evidence_dir: impl Into<PathBuf>) -> Self {
        Self {
            node_binary: "node".to_string(),
            script_path: script_path.into(),
            evidence_dir: evidence_dir.into(),
            headless: true,
            record_video: false,
            allowed_origins: Vec::new(),
            action_timeout_ms: 5000,
        }
    }
}

#[derive(Debug, Deserialize)]
struct RpcResponse {
    id: Option<u64>,
    result: Option<Value>,
    error: Option<RpcErrorPayload>,
}

#[derive(Debug, Deserialize)]
struct RpcErrorPayload {
    message: String,
}

#[derive(Debug, Default, Deserialize)]
struct TelemetryDelta {
    #[serde(default)]
    visited_urls: Vec<String>,
    #[serde(default)]
    blocked_origins: Vec<String>,
    #[serde(default)]
    http_errors: Vec<RawHttpError>,
    #[serde(default)]
    console_errors: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RawHttpError {
    method: String,
    url: String,
    status: u16,
    response_snippet: Option<String>,
    timestamp: String,
}

#[derive(Debug, Deserialize)]
struct SnapshotActionResult {
    snapshot: PageSnapshot,
    #[serde(default)]
    telemetry: TelemetryDelta,
}

#[derive(Debug, Deserialize)]
struct WaitActionResult {
    #[serde(default)]
    telemetry: TelemetryDelta,
}

#[derive(Debug, Deserialize)]
struct ScreenshotActionResult {
    file_path: String,
    #[serde(default)]
    telemetry: TelemetryDelta,
}

#[derive(Debug, Deserialize)]
struct ViewportJpegResult {
    image_base64: String,
    #[serde(default)]
    telemetry: TelemetryDelta,
}

#[derive(Debug, Deserialize)]
struct CloseSessionResult {
    video_path: Option<String>,
    #[serde(default)]
    telemetry: TelemetryDelta,
}

/// Playwright JSON-RPC sidecar driver communicating over stdio pipes.
pub struct PlaywrightSidecarDriver {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
    facts: HostFactsAccumulator,
    last_video_path: Option<PathBuf>,
    closed: bool,
}

impl PlaywrightSidecarDriver {
    pub fn start(config: SidecarConfig) -> Result<Self, BrowserError> {
        if !config.script_path.exists() {
            return Err(BrowserError::Io(format!(
                "Sidecar script not found: {}",
                config.script_path.display()
            )));
        }
        std::fs::create_dir_all(&config.evidence_dir)
            .map_err(|e| BrowserError::Io(format!("Failed creating evidence dir: {e}")))?;

        let mut child = Command::new(&config.node_binary)
            .arg(&config.script_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| BrowserError::Io(format!("Failed spawning Playwright sidecar: {e}")))?;

        let stdin = child.stdin.take().ok_or(BrowserError::NotConnected)?;
        let stdout = child.stdout.take().ok_or(BrowserError::NotConnected)?;

        let mut driver = Self {
            child,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
            next_id: 1,
            facts: HostFactsAccumulator::new(),
            last_video_path: None,
            closed: false,
        };

        driver.call(
            "start_session",
            json!({
                "headless": config.headless,
                "evidence_dir": config.evidence_dir.to_string_lossy(),
                "record_video": config.record_video,
                "allowed_origins": config.allowed_origins,
                "action_timeout_ms": config.action_timeout_ms,
            }),
        )?;

        Ok(driver)
    }

    pub fn facts(&self) -> HostVerifiedFacts {
        self.facts.snapshot_facts()
    }

    pub fn verified_screenshots(&self) -> &[VerifiedScreenshot] {
        self.facts.verified_screenshots()
    }

    pub fn last_video_path(&self) -> Option<&PathBuf> {
        self.last_video_path.as_ref()
    }

    pub fn close(&mut self) -> Result<Option<PathBuf>, BrowserError> {
        if self.closed {
            return Ok(self.last_video_path.clone());
        }
        self.closed = true;

        let val = self.call("close_session", json!({}));
        match val {
            Ok(v) => {
                let parsed: CloseSessionResult = serde_json::from_value(v)
                    .map_err(|e| BrowserError::Protocol(e.to_string()))?;
                self.ingest_telemetry(parsed.telemetry);
                self.last_video_path = parsed.video_path.map(PathBuf::from);
            }
            Err(_) => {
                let _ = self.child.kill();
            }
        }
        // Close stdin so Node's readline loop exits cleanly before wait().
        drop(self.stdin.take());
        let _ = self.child.wait();
        Ok(self.last_video_path.clone())
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, BrowserError> {
        let id = self.next_id;
        self.next_id += 1;

        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let line = serde_json::to_string(&req)
            .map_err(|e| BrowserError::Protocol(format!("Serialize RPC request: {e}")))?;

        let stdin = self.stdin.as_mut().ok_or(BrowserError::NotConnected)?;
        stdin
            .write_all(line.as_bytes())
            .and_then(|_| stdin.write_all(b"\n"))
            .and_then(|_| stdin.flush())
            .map_err(|e| BrowserError::Io(format!("Write to sidecar stdin: {e}")))?;

        let mut resp_line = String::new();
        let read = self
            .stdout
            .read_line(&mut resp_line)
            .map_err(|e| BrowserError::Io(format!("Read from sidecar stdout: {e}")))?;
        if read == 0 {
            return Err(BrowserError::NotConnected);
        }

        let resp: RpcResponse = serde_json::from_str(&resp_line)
            .map_err(|e| BrowserError::Protocol(format!("Invalid RPC response JSON: {e}")))?;
        if resp.id != Some(id) {
            return Err(BrowserError::Protocol(format!(
                "Mismatched RPC id: expected {id}, got {:?}",
                resp.id
            )));
        }
        if let Some(err) = resp.error {
            return Err(BrowserError::ActionFailed(err.message));
        }

        resp.result
            .ok_or_else(|| BrowserError::Protocol("Missing RPC result".to_string()))
    }

    fn call_snapshot_action(
        &mut self,
        method: &str,
        params: Value,
    ) -> Result<PageSnapshot, BrowserError> {
        let val = self.call(method, params)?;
        let parsed: SnapshotActionResult = serde_json::from_value(val)
            .map_err(|e| BrowserError::Protocol(format!("Decode snapshot response: {e}")))?;
        self.facts.record_visited_url(&parsed.snapshot.url);
        self.ingest_telemetry(parsed.telemetry);
        Ok(parsed.snapshot)
    }

    fn ingest_telemetry(&mut self, telemetry: TelemetryDelta) {
        for url in telemetry.visited_urls {
            self.facts.record_visited_url(&url);
        }
        for origin in telemetry.blocked_origins {
            self.facts.record_blocked_origin(&origin);
        }
        for raw in telemetry.http_errors {
            let timestamp = DateTime::parse_from_rfc3339(&raw.timestamp)
                .map(|dt| dt.with_timezone(&Utc))
                .unwrap_or_else(|_| Utc::now());
            self.facts.record_http_error(HttpErrorFact {
                method: raw.method,
                url: raw.url,
                status: raw.status,
                response_snippet: raw.response_snippet,
                timestamp,
            });
        }
        for msg in telemetry.console_errors {
            self.facts.record_console_error(msg);
        }
    }
}

impl BrowserDriver for PlaywrightSidecarDriver {
    fn navigate(&mut self, url: &str) -> Result<PageSnapshot, BrowserError> {
        self.call_snapshot_action("navigate", json!({ "url": url }))
    }

    fn snapshot(&mut self) -> Result<PageSnapshot, BrowserError> {
        self.call_snapshot_action("snapshot", json!({}))
    }

    fn click(&mut self, target: &str) -> Result<PageSnapshot, BrowserError> {
        self.call_snapshot_action("click", json!({ "target": target }))
    }

    fn fill(&mut self, target: &str, value: &str) -> Result<PageSnapshot, BrowserError> {
        self.call_snapshot_action("fill", json!({ "target": target, "value": value }))
    }

    fn select(&mut self, target: &str, option: &str) -> Result<PageSnapshot, BrowserError> {
        self.call_snapshot_action("select", json!({ "target": target, "option": option }))
    }

    fn press(&mut self, key: &str) -> Result<PageSnapshot, BrowserError> {
        self.call_snapshot_action("press", json!({ "key": key }))
    }

    fn wait_for(&mut self, condition: &str) -> Result<(), BrowserError> {
        let val = self.call("wait_for", json!({ "condition": condition }))?;
        let parsed: WaitActionResult = serde_json::from_value(val)
            .map_err(|e| BrowserError::Protocol(format!("Decode wait_for response: {e}")))?;
        self.ingest_telemetry(parsed.telemetry);
        Ok(())
    }

    fn reload(&mut self) -> Result<PageSnapshot, BrowserError> {
        self.call_snapshot_action("reload", json!({}))
    }

    fn screenshot(&mut self, label: &str) -> Result<String, BrowserError> {
        let val = self.call("screenshot", json!({ "label": label }))?;
        let parsed: ScreenshotActionResult = serde_json::from_value(val)
            .map_err(|e| BrowserError::Protocol(format!("Decode screenshot response: {e}")))?;
        self.ingest_telemetry(parsed.telemetry);
        let verified = self.facts.record_screenshot(label, &parsed.file_path)?;
        Ok(verified.file_path.to_string_lossy().to_string())
    }

    fn capture_viewport_jpeg(&mut self, quality: u8) -> Result<String, BrowserError> {
        let val = self.call("capture_viewport_jpeg", json!({ "quality": quality }))?;
        let parsed: ViewportJpegResult = serde_json::from_value(val)
            .map_err(|e| BrowserError::Protocol(format!("Decode viewport jpeg response: {e}")))?;
        self.ingest_telemetry(parsed.telemetry);
        Ok(parsed.image_base64)
    }

    fn click_at(&mut self, x: f64, y: f64) -> Result<PageSnapshot, BrowserError> {
        self.call_snapshot_action("click_at", json!({ "x": x, "y": y }))
    }

    fn fill_no_snapshot(&mut self, target: &str, value: &str) -> Result<(), BrowserError> {
        let val = self.call(
            "fill",
            json!({ "target": target, "value": value, "skip_snapshot": true }),
        )?;
        let parsed: WaitActionResult = serde_json::from_value(val)
            .map_err(|e| BrowserError::Protocol(format!("Decode fill response: {e}")))?;
        self.ingest_telemetry(parsed.telemetry);
        Ok(())
    }

    fn select_no_snapshot(&mut self, target: &str, option: &str) -> Result<(), BrowserError> {
        let val = self.call(
            "select",
            json!({ "target": target, "option": option, "skip_snapshot": true }),
        )?;
        let parsed: WaitActionResult = serde_json::from_value(val)
            .map_err(|e| BrowserError::Protocol(format!("Decode select response: {e}")))?;
        self.ingest_telemetry(parsed.telemetry);
        Ok(())
    }

    fn press_no_snapshot(&mut self, key: &str) -> Result<(), BrowserError> {
        let val = self.call("press", json!({ "key": key, "skip_snapshot": true }))?;
        let parsed: WaitActionResult = serde_json::from_value(val)
            .map_err(|e| BrowserError::Protocol(format!("Decode press response: {e}")))?;
        self.ingest_telemetry(parsed.telemetry);
        Ok(())
    }
}

impl Drop for PlaywrightSidecarDriver {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
