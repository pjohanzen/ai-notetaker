//! Passive meeting detection. Owned by `tray-detection`.
//!
//! Signals that need no permission: Core Audio's `kAudioDevicePropertyDeviceIsRunningSomewhere`
//! on the default input device, followed across device changes, and the calendar events the app
//! already reads (`Agenda::events_snapshot`). Optionally the name of the app using the
//! microphone, from Core Audio's process objects: only processes with a bundle id, never this
//! app. The rules are in `docs/swarm/phase3.5/PLAN.md` ("Detection state machine") and the
//! `DETECTION_*` constants in `contracts.rs`.
//!
//! It never records by itself and never takes focus: it emits `meeting-detected` and
//! `meeting-detection-cleared`, and refreshes the menu bar item. Nothing else.

pub mod commands;

use tauri::AppHandle;

use crate::contracts::{AppError, AppResult, MeetingDetection, Settings};

/// Managed state: the listener and the state machine.
#[derive(Default)]
pub struct Detector {}

/// Starts listening when Settings has detection on. Called once from `setup`.
pub fn start(app: &AppHandle) -> AppResult<()> {
    let _ = app;
    Err(AppError::NotImplemented("meeting detection".into()))
}

/// Starts or stops listening after Settings were saved. Turning it off clears an open prompt.
pub fn apply_settings(app: &AppHandle, settings: &Settings) {
    let _ = (app, settings);
}

/// This app started recording: clear any prompt and suppress new ones.
pub fn recording_started(app: &AppHandle) {
    let _ = app;
}

/// This app stopped recording: cooldown, and the stretch of microphone use still going on
/// counts as dismissed.
pub fn recording_stopped(app: &AppHandle) {
    let _ = app;
}

/// The open prompt, if any.
pub fn current(app: &AppHandle) -> Option<MeetingDetection> {
    let _ = app;
    None
}

/// `NotFound` when `id` is not the open prompt.
pub fn dismiss(app: &AppHandle, id: &str) -> AppResult<()> {
    let _ = (app, id);
    Err(AppError::NotImplemented("meeting detection".into()))
}

/// `NotFound` when `id` is not the open prompt.
pub fn snooze(app: &AppHandle, id: &str) -> AppResult<()> {
    let _ = (app, id);
    Err(AppError::NotImplemented("meeting detection".into()))
}

/// Removes the Core Audio listeners. From `RunEvent::Exit`.
pub fn shutdown(app: &AppHandle) {
    let _ = app;
}
