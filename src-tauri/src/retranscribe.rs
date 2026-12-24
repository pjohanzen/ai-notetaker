//! Transcribing a meeting's stored audio again. Owned by `audio-glossary-retranscribe`.

use tauri::{AppHandle, State};

use crate::{
    commands::AppState,
    contracts::{AppError, AppResult, MeetingDetail, RetranscribeOptions},
};

/// Resolves with the meeting once its new transcript is in place; `import-progress` events report
/// the stages. Nothing changes until the new transcript is complete, and nothing at all when it
/// fails. `PrivacyLocked` for a Local-Only meeting with a cloud engine, with no override.
#[tauri::command]
pub async fn retranscribe_meeting(
    _app: AppHandle,
    _state: State<'_, AppState>,
    _id: String,
    _options: RetranscribeOptions,
) -> AppResult<MeetingDetail> {
    Err(AppError::NotImplemented("retranscribe_meeting".into()))
}
