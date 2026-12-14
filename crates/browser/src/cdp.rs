use std::path::PathBuf;

use crate::facts::HostFactsAccumulator;
use crate::{BrowserDriver, BrowserError, PageSnapshot};

#[derive(Debug, Clone)]
pub struct CdpConfig {
    pub chrome_binary: String,
    pub debug_port: u16,
    pub evidence_dir: PathBuf,
    pub headless: bool,
    pub allowed_origins: Vec<String>,
}

impl Default for CdpConfig {
    fn default() -> Self {
        Self {
            chrome_binary: "chrome".to_string(),
            debug_port: 9222,
            evidence_dir: PathBuf::from("evidence"),
            headless: true,
            allowed_origins: Vec::new(),
        }
    }
}

impl CdpConfig {
    pub fn new(evidence_dir: impl Into<PathBuf>) -> Self {
        Self {
            evidence_dir: evidence_dir.into(),
            ..Self::default()
        }
    }
}

/// Pure-Rust CDP driver target for Phase 5 parity migration off the Node sidecar.
#[derive(Debug, Clone)]
pub struct CdpDriver {
    pub config: CdpConfig,
    facts: HostFactsAccumulator,
    current_url: String,
    connected: bool,
}

impl CdpDriver {
    pub fn new(config: CdpConfig) -> Self {
        Self {
            config,
            facts: HostFactsAccumulator::new(),
            current_url: String::new(),
            connected: false,
        }
    }

    pub fn parity_capabilities() -> &'static [&'static str] {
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
    }

    pub fn facts(&self) -> &HostFactsAccumulator {
        &self.facts
    }

    pub fn is_connected(&self) -> bool {
        self.connected
    }

    fn require_connected(&self) -> Result<(), BrowserError> {
        if !self.connected {
            return Err(BrowserError::NotConnected);
        }
        Ok(())
    }
}

impl BrowserDriver for CdpDriver {
    fn navigate(&mut self, url: &str) -> Result<PageSnapshot, BrowserError> {
        self.require_connected()?;
        self.current_url = url.to_string();
        self.facts.record_visited_url(url);
        Err(BrowserError::NotImplemented("CDP transport attach"))
    }

    fn snapshot(&mut self) -> Result<PageSnapshot, BrowserError> {
        self.require_connected()?;
        Err(BrowserError::NotImplemented("CDP DOM.getDocument"))
    }

    fn click(&mut self, _target: &str) -> Result<PageSnapshot, BrowserError> {
        self.require_connected()?;
        Err(BrowserError::NotImplemented("CDP Input.dispatchMouseEvent"))
    }

    fn fill(&mut self, _target: &str, _value: &str) -> Result<PageSnapshot, BrowserError> {
        self.require_connected()?;
        Err(BrowserError::NotImplemented("CDP Input.insertText"))
    }

    fn select(&mut self, _target: &str, _option: &str) -> Result<PageSnapshot, BrowserError> {
        self.require_connected()?;
        Err(BrowserError::NotImplemented("CDP Runtime.evaluate select"))
    }

    fn press(&mut self, _key: &str) -> Result<PageSnapshot, BrowserError> {
        self.require_connected()?;
        Err(BrowserError::NotImplemented("CDP Input.dispatchKeyEvent"))
    }

    fn wait_for(&mut self, _condition: &str) -> Result<(), BrowserError> {
        self.require_connected()?;
        Err(BrowserError::NotImplemented("CDP Page.lifecycleEvent"))
    }

    fn reload(&mut self) -> Result<PageSnapshot, BrowserError> {
        self.require_connected()?;
        Err(BrowserError::NotImplemented("CDP Page.reload"))
    }

    fn screenshot(&mut self, _label: &str) -> Result<String, BrowserError> {
        self.require_connected()?;
        Err(BrowserError::NotImplemented("CDP Page.captureScreenshot"))
    }
}
