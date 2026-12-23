//! Co-pilot commands. Owned by `live-copilot`.

use rusqlite::{OptionalExtension, params};
use tauri::{AppHandle, Emitter, State};

use crate::{
    commands::AppState,
    contracts::{
        AGENDA_ITEM_MAX_CHARS, AgendaItem, AgendaOwner, AgendaSource, AppError, AppResult,
        CopilotContext, MarkerKind, MeetingInsights, MeetingMarker, event,
    },
};

use super::{CopilotHub, agenda_from_notes};

const MARKER_TEXT_MAX_CHARS: usize = 500;

fn validate_agenda_text(text: &str) -> AppResult<&str> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "Agenda item text cannot be empty.".into(),
        ));
    }
    if trimmed.chars().count() > AGENDA_ITEM_MAX_CHARS {
        return Err(AppError::InvalidInput(format!(
            "Agenda item text must be at most {AGENDA_ITEM_MAX_CHARS} characters."
        )));
    }
    Ok(trimmed)
}

fn validate_marker_text(text: &str) -> AppResult<&str> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "Marker text cannot be empty.".into(),
        ));
    }
    if trimmed.chars().count() > MARKER_TEXT_MAX_CHARS {
        return Err(AppError::InvalidInput(format!(
            "Marker text must be at most {MARKER_TEXT_MAX_CHARS} characters."
        )));
    }
    Ok(trimmed)
}

fn emit_insights_refresh(app: &AppHandle, meeting_id: String) {
    let _ = app.emit(
        event::MEETING_INSIGHTS,
        MeetingInsights {
            meeting_id,
            warning: None,
        },
    );
}

/// By position. An event's agenda is seeded from the event's notes the first time.
#[tauri::command(async)]
pub fn agenda_items(state: State<'_, AppState>, owner: AgendaOwner) -> AppResult<Vec<AgendaItem>> {
    let items = state.store.agenda_items(&owner)?;
    if items.is_empty()
        && let AgendaOwner::Event { ref event_id } = owner
        && let Ok(event) = state.agenda.event(event_id)
        && let Some(notes) = event.notes.as_deref()
    {
        let seeded = agenda_from_notes(notes);
        if !seeded.is_empty() {
            return state.store.seed_agenda(&owner, &seeded);
        }
    }
    Ok(items)
}

/// Text is trimmed and at most `AGENDA_ITEM_MAX_CHARS`. Returns the whole agenda.
#[tauri::command(async)]
pub fn add_agenda_item(
    state: State<'_, AppState>,
    owner: AgendaOwner,
    text: String,
) -> AppResult<Vec<AgendaItem>> {
    let trimmed = validate_agenda_text(&text)?;
    state
        .store
        .add_agenda_item(&owner, trimmed, AgendaSource::User)
}

#[tauri::command(async)]
pub fn update_agenda_item(
    state: State<'_, AppState>,
    id: String,
    text: String,
) -> AppResult<Vec<AgendaItem>> {
    let trimmed = validate_agenda_text(&text)?;
    state.store.update_agenda_item(&id, trimmed)
}

/// `checked_at_ms` is the meeting time, when checked during the recording.
#[tauri::command(async)]
pub fn set_agenda_item_checked(
    state: State<'_, AppState>,
    id: String,
    checked: bool,
    checked_at_ms: Option<i64>,
) -> AppResult<Vec<AgendaItem>> {
    if let Some(ms) = checked_at_ms
        && ms < 0
    {
        return Err(AppError::InvalidInput(
            "Agenda item timestamp must be non-negative.".into(),
        ));
    }
    state
        .store
        .set_agenda_item_checked(&id, checked, checked_at_ms)
}

#[tauri::command(async)]
pub fn delete_agenda_item(state: State<'_, AppState>, id: String) -> AppResult<Vec<AgendaItem>> {
    state.store.delete_agenda_item(&id)
}

/// An `action` marker also creates an open commitment at once.
#[tauri::command(async)]
pub fn create_marker(
    app: AppHandle,
    state: State<'_, AppState>,
    meeting_id: String,
    kind: MarkerKind,
    timestamp_ms: i64,
    text: String,
) -> AppResult<MeetingMarker> {
    let trimmed = validate_marker_text(&text)?;
    if timestamp_ms < 0 {
        return Err(AppError::InvalidInput(
            "Marker timestamp must be non-negative.".into(),
        ));
    }
    let marker = state
        .store
        .create_marker(&meeting_id, kind, timestamp_ms, trimmed)?;
    if marker.kind == MarkerKind::Action {
        emit_insights_refresh(&app, meeting_id);
    }
    Ok(marker)
}

#[tauri::command(async)]
pub fn update_marker(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    text: String,
) -> AppResult<MeetingMarker> {
    let trimmed = validate_marker_text(&text)?;
    let marker = state.store.update_marker(&id, trimmed)?;
    if marker.kind == MarkerKind::Action {
        emit_insights_refresh(&app, marker.meeting_id.clone());
    }
    Ok(marker)
}

/// Also deletes the commitment an action marker created.
#[tauri::command(async)]
pub fn delete_marker(app: AppHandle, state: State<'_, AppState>, id: String) -> AppResult<()> {
    let action_meeting_id = state
        .store
        .with_conn(|conn| {
            conn.prepare_cached("SELECT meeting_id, kind FROM meeting_markers WHERE id = ?1")
                .map_err(|e| AppError::Storage(e.to_string()))?
                .query_row(params![id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .optional()
                .map_err(|e| AppError::Storage(e.to_string()))
        })?
        .and_then(|(meeting_id, kind)| (kind == "action").then_some(meeting_id));

    state.store.delete_marker(&id)?;
    if let Some(meeting_id) = action_meeting_id {
        emit_insights_refresh(&app, meeting_id);
    }
    Ok(())
}

/// By time.
#[tauri::command(async)]
pub fn list_markers(
    state: State<'_, AppState>,
    meeting_id: String,
) -> AppResult<Vec<MeetingMarker>> {
    state.store.list_markers(&meeting_id)
}

/// The Prior Context cards shown now. No cards when the meeting is not recording.
#[tauri::command(async)]
pub fn copilot_context(
    hub: State<'_, CopilotHub>,
    meeting_id: String,
) -> AppResult<CopilotContext> {
    if let Some(live) = hub.current()
        && live.meeting_id() == meeting_id
    {
        return Ok(live.latest_context());
    }
    Ok(CopilotContext {
        meeting_id,
        cards: Vec::new(),
    })
}
