//! Co-pilot commands. Owned by `live-copilot`.

use tauri::State;

use crate::{
    commands::AppState,
    contracts::{
        AgendaItem, AgendaOwner, AppError, AppResult, CopilotContext, MarkerKind, MeetingMarker,
    },
};

use super::CopilotHub;

fn pending(what: &str) -> AppError {
    AppError::NotImplemented(format!("{what} (live-copilot)"))
}

/// By position. An event's agenda is seeded from the event's notes the first time.
#[tauri::command(async)]
pub fn agenda_items(state: State<'_, AppState>, owner: AgendaOwner) -> AppResult<Vec<AgendaItem>> {
    let _ = (state, owner);
    Err(pending("agenda_items"))
}

/// Text is trimmed and at most `AGENDA_ITEM_MAX_CHARS`. Returns the whole agenda.
#[tauri::command(async)]
pub fn add_agenda_item(
    state: State<'_, AppState>,
    owner: AgendaOwner,
    text: String,
) -> AppResult<Vec<AgendaItem>> {
    let _ = (state, owner, text);
    Err(pending("add_agenda_item"))
}

#[tauri::command(async)]
pub fn update_agenda_item(
    state: State<'_, AppState>,
    id: String,
    text: String,
) -> AppResult<Vec<AgendaItem>> {
    let _ = (state, id, text);
    Err(pending("update_agenda_item"))
}

/// `checked_at_ms` is the meeting time, when checked during the recording.
#[tauri::command(async)]
pub fn set_agenda_item_checked(
    state: State<'_, AppState>,
    id: String,
    checked: bool,
    checked_at_ms: Option<i64>,
) -> AppResult<Vec<AgendaItem>> {
    let _ = (state, id, checked, checked_at_ms);
    Err(pending("set_agenda_item_checked"))
}

#[tauri::command(async)]
pub fn delete_agenda_item(state: State<'_, AppState>, id: String) -> AppResult<Vec<AgendaItem>> {
    let _ = (state, id);
    Err(pending("delete_agenda_item"))
}

/// An `action` marker also creates an open commitment at once.
#[tauri::command(async)]
pub fn create_marker(
    state: State<'_, AppState>,
    meeting_id: String,
    kind: MarkerKind,
    timestamp_ms: i64,
    text: String,
) -> AppResult<MeetingMarker> {
    let _ = (state, meeting_id, kind, timestamp_ms, text);
    Err(pending("create_marker"))
}

#[tauri::command(async)]
pub fn update_marker(
    state: State<'_, AppState>,
    id: String,
    text: String,
) -> AppResult<MeetingMarker> {
    let _ = (state, id, text);
    Err(pending("update_marker"))
}

/// Also deletes the commitment an action marker created.
#[tauri::command(async)]
pub fn delete_marker(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let _ = (state, id);
    Err(pending("delete_marker"))
}

/// By time.
#[tauri::command(async)]
pub fn list_markers(
    state: State<'_, AppState>,
    meeting_id: String,
) -> AppResult<Vec<MeetingMarker>> {
    let _ = (state, meeting_id);
    Err(pending("list_markers"))
}

/// The Prior Context cards shown now. No cards when the meeting is not recording.
#[tauri::command(async)]
pub fn copilot_context(
    hub: State<'_, CopilotHub>,
    meeting_id: String,
) -> AppResult<CopilotContext> {
    let _ = (hub, meeting_id);
    Err(pending("copilot_context"))
}
