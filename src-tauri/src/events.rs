//! Shared progress-event contract between the Rust pipeline and the webview.
//!
//! Every long-running command emits `PROGRESS_EVENT` payloads so the frontend can
//! render a real progress state instead of a static string.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

/// Event name the frontend listens on.
pub const PROGRESS_EVENT: &str = "onion://progress";

/// Pipeline stage identifiers. Kept as a plain enum so the frontend can switch on
/// a stable, serialized lowercase string.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Download,
    Model,
    Transcribe,
    Analyze,
    Crop,
    Render,
}

/// A single progress update.
///
/// `percent` is `None` when the stage cannot report meaningful completion
/// (e.g. an opaque subprocess); the frontend should show an indeterminate bar.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Progress {
    pub job_id: String,
    pub stage: Stage,
    pub message: String,
    pub percent: Option<f32>,
}

/// Emit a progress update. Emission failures are non-fatal by design: losing a
/// progress frame must never abort the pipeline.
pub fn emit(app: &AppHandle, job_id: &str, stage: Stage, message: impl Into<String>, percent: Option<f32>) {
    let payload = Progress {
        job_id: job_id.to_string(),
        stage,
        message: message.into(),
        percent: percent.map(|p| p.clamp(0.0, 100.0)),
    };
    if let Err(e) = app.emit(PROGRESS_EVENT, payload) {
        eprintln!("failed to emit progress event: {e}");
    }
}
