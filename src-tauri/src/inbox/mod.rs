//! The Audio Inbox: a folder whose new audio files become meetings. Owned by `audio-inbox`.

pub(crate) mod records;

use tauri::{AppHandle, State};

use crate::contracts::{AppError, AppResult, InboxState, InboxStatus, Settings};

/// Managed state.
#[derive(Default)]
pub struct Inbox;

/// At startup, with no `before`, and after every save of Settings. Returns at once. When a save
/// turns the inbox on or points it at another folder, the files already there are left alone.
pub fn apply_settings(_app: &AppHandle, _before: Option<&Settings>, _settings: &Settings) {}

/// A recording started or stopped: imports wait while one runs.
pub fn recording_changed(_app: &AppHandle) {}

/// From `RunEvent::Exit`. Must not wait for an import.
pub fn shutdown(_app: &AppHandle) {}

#[tauri::command(async)]
pub fn inbox_status(_inbox: State<'_, Inbox>) -> AppResult<InboxStatus> {
    Ok(InboxStatus {
        state: InboxState::Off,
        waiting: 0,
        existing: 0,
        message: None,
        recent: Vec::new(),
    })
}

/// Imports the files that were in the folder when the inbox was turned on.
#[tauri::command(async)]
pub fn import_existing_inbox_files(_inbox: State<'_, Inbox>) -> AppResult<InboxStatus> {
    Err(AppError::NotImplemented(
        "import_existing_inbox_files".into(),
    ))
}
