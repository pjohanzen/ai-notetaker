//! Detection commands. Owned by `tray-detection`.

use tauri::AppHandle;

use crate::contracts::{AppResult, MeetingDetection};

#[tauri::command(async)]
pub fn meeting_detection(app: AppHandle) -> Option<MeetingDetection> {
    super::current(&app)
}

#[tauri::command(async)]
pub fn dismiss_meeting_detection(app: AppHandle, id: String) -> AppResult<()> {
    super::dismiss(&app, &id)
}

#[tauri::command(async)]
pub fn snooze_meeting_detection(app: AppHandle, id: String) -> AppResult<()> {
    super::snooze(&app, &id)
}
