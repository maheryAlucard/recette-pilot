pub mod cdp;
pub mod facts;
pub mod sidecar;
pub mod video;

pub use cdp::{CdpConfig, CdpDriver};
pub use facts::{HostFactsAccumulator, VerifiedScreenshot};
pub use sidecar::{PlaywrightSidecarDriver, SidecarConfig};
pub use video::compress_run_video;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum BrowserError {
    #[error("Browser driver not connected")]
    NotConnected,
    #[error("Navigation failed: {0}")]
    NavigationFailed(String),
    #[error("Action failed: {0}")]
    ActionFailed(String),
    #[error("Protocol error: {0}")]
    Protocol(String),
    #[error("I/O error: {0}")]
    Io(String),
    #[error("Feature not yet implemented: {0}")]
    NotImplemented(&'static str),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InteractiveElement {
    pub index: usize,
    pub role: String,
    pub label: String,
    pub name: Option<String>,
    pub value: Option<String>,
    pub disabled: bool,
    pub required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageSnapshot {
    pub url: String,
    pub title: String,
    pub active_modal: Option<String>,
    pub alerts: Vec<String>,
    pub elements: Vec<InteractiveElement>,
}

/// Browser driver abstraction (Phase 1 Playwright JSON-RPC sidecar; Phase 5 chromiumoxide).
pub trait BrowserDriver {
    fn navigate(&mut self, url: &str) -> Result<PageSnapshot, BrowserError>;
    fn snapshot(&mut self) -> Result<PageSnapshot, BrowserError>;
    fn click(&mut self, target: &str) -> Result<PageSnapshot, BrowserError>;
    fn fill(&mut self, target: &str, value: &str) -> Result<PageSnapshot, BrowserError>;
    fn select(&mut self, target: &str, option: &str) -> Result<PageSnapshot, BrowserError>;
    fn press(&mut self, key: &str) -> Result<PageSnapshot, BrowserError>;
    fn wait_for(&mut self, condition: &str) -> Result<(), BrowserError>;
    fn reload(&mut self) -> Result<PageSnapshot, BrowserError>;
    fn screenshot(&mut self, label: &str) -> Result<String, BrowserError>;

    /// Capture a lightweight viewport JPEG as base64 for on-demand LLM visual inspection.
    fn capture_viewport_jpeg(&mut self, _quality: u8) -> Result<String, BrowserError> {
        Err(BrowserError::NotImplemented("capture_viewport_jpeg"))
    }

    /// Click at viewport pixel coordinates `(x, y)` for non-semantic/canvas elements.
    fn click_at(&mut self, _x: f64, _y: f64) -> Result<PageSnapshot, BrowserError> {
        Err(BrowserError::NotImplemented("click_at"))
    }

    /// Fill an input without capturing a DOM snapshot (used mid-batch for speed).
    fn fill_no_snapshot(&mut self, target: &str, value: &str) -> Result<(), BrowserError> {
        self.fill(target, value).map(|_| ())
    }

    /// Select an option without capturing a DOM snapshot (used mid-batch for speed).
    fn select_no_snapshot(&mut self, target: &str, option: &str) -> Result<(), BrowserError> {
        self.select(target, option).map(|_| ())
    }

    /// Press a key without capturing a DOM snapshot (used mid-batch for speed).
    fn press_no_snapshot(&mut self, key: &str) -> Result<(), BrowserError> {
        self.press(key).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    use chrono::Utc;
    use recette_core::HttpErrorFact;

    use super::*;

    fn temp_file(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("recettepilot_test_{nanos}_{name}"))
    }

    #[test]
    fn host_facts_deduplicates_origins_and_tracks_errors() {
        let mut facts = HostFactsAccumulator::new();
        facts.record_visited_url("https://dev.bluestocks.xyz/purchases/avant-saisie/create");
        facts.record_visited_url("https://dev.bluestocks.xyz/dashboard");
        facts.record_blocked_origin("https://evil.example.com/track");
        facts.record_console_error("Uncaught TypeError: x is undefined".to_string());
        facts.record_http_error(HttpErrorFact {
            method: "POST".to_string(),
            url: "https://dev.bluestocks.xyz/api/fail".to_string(),
            status: 500,
            response_snippet: Some("Internal error".to_string()),
            timestamp: Utc::now(),
        });

        let snap = facts.snapshot_facts();
        assert_eq!(snap.visited_origins, vec!["https://dev.bluestocks.xyz"]);
        assert_eq!(snap.blocked_origins, vec!["https://evil.example.com"]);
        assert_eq!(snap.console_errors.len(), 1);
        assert_eq!(snap.http_errors.len(), 1);
        assert!(facts.has_http_errors());
    }

    #[test]
    fn host_facts_verifies_screenshot_sha256_and_rejects_missing() {
        let mut facts = HostFactsAccumulator::new();
        let missing = temp_file("does_not_exist.png");
        assert!(facts.record_screenshot("missing", &missing).is_err());

        let valid = temp_file("valid.png");
        let mut f = std::fs::File::create(&valid).unwrap();
        f.write_all(b"fake-png-bytes").unwrap();
        drop(f);

        let verified = facts.record_screenshot("step1", &valid).unwrap();
        assert_eq!(verified.sha256.len(), 64);
        assert_eq!(verified.bytes_len, 14);
        assert_eq!(facts.verified_screenshots().len(), 1);

        let _ = std::fs::remove_file(valid);
    }

    #[test]
    fn cdp_driver_exposes_parity_capabilities_and_requires_connection() {
        assert_eq!(
            CdpDriver::parity_capabilities(),
            &[
                "navigate",
                "snapshot",
                "click",
                "fill",
                "select",
                "press",
                "wait_for",
                "reload",
                "screenshot",
            ]
        );
        let mut driver = CdpDriver::new(CdpConfig::new("evidence"));
        assert!(!driver.is_connected());
        assert!(matches!(driver.snapshot(), Err(BrowserError::NotConnected)));
    }
}
