//! Copy and export commands. Owned by `export-clipboard`.

use tauri::{AppHandle, State};

use crate::{
    commands::AppState,
    contracts::{AppError, AppResult, CopyFormat, NoteSource},
};

// Named so the crates the owner builds on are part of the baseline.
const _MARKDOWN_OPTIONS: pulldown_cmark::Options = pulldown_cmark::Options::empty();
type _Pasteboard = objc2_app_kit::NSPasteboard;

/// Copies the saved text of a meeting: `Rich` puts HTML and plain text without citations on the
/// pasteboard, `Markdown` the Markdown as saved. `NotFound` for a missing note or a recipe run of
/// another meeting.
#[tauri::command]
pub async fn copy_note(
    app: AppHandle,
    state: State<'_, AppState>,
    meeting_id: String,
    source: NoteSource,
    format: CopyFormat,
) -> AppResult<()> {
    let _ = (app, state, meeting_id, source, format);
    Err(AppError::NotImplemented("copying notes".into()))
}

/// Saves the Markdown, citations included, where the user picks in the Save panel. `None` when
/// the panel was cancelled; otherwise the file name written.
#[tauri::command]
pub async fn export_note(
    app: AppHandle,
    state: State<'_, AppState>,
    meeting_id: String,
    source: NoteSource,
) -> AppResult<Option<String>> {
    let _ = (app, state, meeting_id, source);
    Err(AppError::NotImplemented("exporting notes".into()))
}
