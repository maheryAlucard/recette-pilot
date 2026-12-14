use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use recette_core::{HostVerifiedFacts, HttpErrorFact};
use sha2::{Digest, Sha256};
use url::Url;

use crate::BrowserError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedScreenshot {
    pub label: String,
    pub file_path: PathBuf,
    pub sha256: String,
    pub bytes_len: u64,
    pub recorded_at: DateTime<Utc>,
}

/// Host-owned immutable accumulator of ground-truth browser observations.
#[derive(Debug, Default, Clone)]
pub struct HostFactsAccumulator {
    facts: HostVerifiedFacts,
    screenshots: Vec<VerifiedScreenshot>,
}

impl HostFactsAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_visited_url(&mut self, raw_url: &str) {
        let origin = normalize_origin(raw_url);
        if !origin.is_empty() && !self.facts.visited_origins.contains(&origin) {
            self.facts.visited_origins.push(origin);
        }
    }

    pub fn record_blocked_origin(&mut self, raw_origin: &str) {
        let origin = normalize_origin(raw_origin);
        if !origin.is_empty() && !self.facts.blocked_origins.contains(&origin) {
            self.facts.blocked_origins.push(origin);
        }
    }

    pub fn record_http_error(&mut self, fact: HttpErrorFact) {
        self.facts.http_errors.push(fact);
    }

    pub fn record_console_error(&mut self, message: String) {
        if !message.trim().is_empty() {
            self.facts.console_errors.push(message);
        }
    }

    /// Reads the screenshot file written by the driver, verifies it is non-empty,
    /// and computes its SHA-256 hex digest directly on the Rust host.
    pub fn record_screenshot(
        &mut self,
        label: impl Into<String>,
        path: impl AsRef<Path>,
    ) -> Result<VerifiedScreenshot, BrowserError> {
        let path_ref = path.as_ref();
        let file = File::open(path_ref).map_err(|e| {
            BrowserError::Io(format!(
                "Screenshot missing at '{}': {e}",
                path_ref.display()
            ))
        })?;
        let metadata = file
            .metadata()
            .map_err(|e| BrowserError::Io(format!("Failed to stat screenshot: {e}")))?;
        if metadata.len() == 0 {
            return Err(BrowserError::Io(format!(
                "Screenshot file '{}' is empty",
                path_ref.display()
            )));
        }

        let mut reader = BufReader::new(file);
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 8192];
        loop {
            let read = reader
                .read(&mut buf)
                .map_err(|e| BrowserError::Io(format!("Failed reading screenshot: {e}")))?;
            if read == 0 {
                break;
            }
            hasher.update(&buf[..read]);
        }
        let sha256 = hex::encode(hasher.finalize());
        let path_string = path_ref.to_string_lossy().to_string();
        if !self.facts.screenshot_paths.contains(&path_string) {
            self.facts.screenshot_paths.push(path_string);
        }

        let verified = VerifiedScreenshot {
            label: label.into(),
            file_path: path_ref.to_path_buf(),
            sha256,
            bytes_len: metadata.len(),
            recorded_at: Utc::now(),
        };
        self.screenshots.push(verified.clone());
        Ok(verified)
    }

    pub fn snapshot_facts(&self) -> HostVerifiedFacts {
        self.facts.clone()
    }

    pub fn verified_screenshots(&self) -> &[VerifiedScreenshot] {
        &self.screenshots
    }

    pub fn has_http_errors(&self) -> bool {
        !self.facts.http_errors.is_empty()
    }
}

fn normalize_origin(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(parsed) = Url::parse(trimmed) {
        let origin = parsed.origin().ascii_serialization();
        if origin != "null" {
            return origin;
        }
    }
    trimmed.trim_end_matches('/').to_string()
}
