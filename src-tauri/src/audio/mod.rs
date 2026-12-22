//! Microphone and system audio capture. Owned by `macos-audio`.
//!
//! The public signatures below are the contract. Bodies returning `NotImplemented` are
//! the Wave 0 baseline: they fail loudly and never return invented audio or levels.

use crate::contracts::{
    AppError, AppResult, BoxFuture, CaptureConfig, CaptureOutputs, CaptureSummary,
    PermissionReport, PermissionState, PrivacyPane,
};

/// A running capture. Dropping it without calling [`Capture::stop`] must still release
/// every Core Audio object and finalize the recording file.
pub struct Capture {}

impl Capture {
    /// Starts both tracks. Fails rather than recording one track silently.
    pub fn start(_config: CaptureConfig, _outputs: CaptureOutputs) -> AppResult<Self> {
        Err(AppError::NotImplemented("audio capture".into()))
    }

    pub fn elapsed_ms(&self) -> i64 {
        0
    }

    /// Stops both tracks, closes the frame channels, and finalizes the `.m4a`. Blocking.
    pub fn stop(self) -> AppResult<CaptureSummary> {
        Err(AppError::NotImplemented("audio capture".into()))
    }
}

/// Current permissions, without prompting.
pub fn permissions() -> PermissionReport {
    PermissionReport {
        microphone: PermissionState::Unknown,
        system_audio: PermissionState::Unknown,
    }
}

/// Prompts for whichever permission has not been decided, then reports both.
pub fn request_permissions() -> BoxFuture<'static, AppResult<PermissionReport>> {
    Box::pin(async { Err(AppError::NotImplemented("permission prompt".into())) })
}

/// Opens the matching Privacy & Security page in System Settings.
pub fn open_privacy_settings(_pane: PrivacyPane) -> AppResult<()> {
    Err(AppError::NotImplemented("privacy settings".into()))
}
