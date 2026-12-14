use std::path::{Path, PathBuf};
use std::process::Command;

use crate::BrowserError;

/// Compresses a raw Playwright run recording (`.webm`) into a compact `.mp4`
/// using local `ffmpeg` (`libx264`, `-crf 28`, `+faststart`, no audio).
pub fn compress_run_video(input_path: &Path, output_path: &Path) -> Result<PathBuf, BrowserError> {
    if !input_path.exists() {
        return Err(BrowserError::Io(format!(
            "Input video not found: {}",
            input_path.display()
        )));
    }
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| BrowserError::Io(format!("Failed creating video output dir: {e}")))?;
    }

    let output = Command::new("ffmpeg")
        .args([
            "-y",
            "-i",
            &input_path.to_string_lossy(),
            "-c:v",
            "libx264",
            "-preset",
            "fast",
            "-crf",
            "28",
            "-movflags",
            "+faststart",
            "-an",
            &output_path.to_string_lossy(),
        ])
        .output()
        .map_err(|e| BrowserError::Io(format!("Failed to spawn ffmpeg: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(BrowserError::ActionFailed(format!(
            "ffmpeg exited with {}: {}",
            output.status,
            stderr.trim()
        )));
    }

    Ok(output_path.to_path_buf())
}
