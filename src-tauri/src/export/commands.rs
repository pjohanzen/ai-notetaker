//! Copy and export commands. Owned by `export-clipboard`.

use std::{fs, path::Path, sync::Arc};

use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::{
    commands::{self, AppState},
    contracts::{AppError, AppResult, CopyFormat, NoteSource},
    storage::{Store, safe_file_stem},
};

use super::{
    markdown::render_rich,
    pasteboard::{PasteboardPayload, write_general_pasteboard},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedNote {
    pub text: String,
    pub meeting_title: String,
    pub source_label: String,
}

/// Reads the saved note text from the Store, never from the UI.
pub(crate) fn resolve_note(
    store: &Store,
    meeting_id: &str,
    source: &NoteSource,
) -> AppResult<ResolvedNote> {
    let detail = store.meeting(meeting_id)?;
    let meeting_title = detail.meeting.title;

    match source {
        NoteSource::Enhanced => {
            let text = detail
                .enhanced_notes
                .filter(|notes| !notes.trim().is_empty())
                .ok_or_else(|| {
                    AppError::NotFound("This meeting has no enhanced notes yet.".into())
                })?;
            Ok(ResolvedNote {
                text,
                meeting_title,
                source_label: "Enhanced Notes".into(),
            })
        }
        NoteSource::Raw => {
            if detail.raw_notes.trim().is_empty() {
                return Err(AppError::InvalidInput("There are no notes to copy.".into()));
            }
            Ok(ResolvedNote {
                text: detail.raw_notes,
                meeting_title,
                source_label: "My Notes".into(),
            })
        }
        NoteSource::RecipeRun { run_id } => {
            let run = store.recipe_run(run_id)?;
            if run.meeting_id != meeting_id {
                return Err(AppError::NotFound(format!(
                    "Recipe run not found: {run_id}"
                )));
            }
            if run.output.trim().is_empty() {
                return Err(AppError::InvalidInput("There are no notes to copy.".into()));
            }
            Ok(ResolvedNote {
                text: run.output,
                meeting_title,
                source_label: run.recipe_name,
            })
        }
    }
}

/// Builds the suggested `.md` file name for `export_note`. A long title is shortened first, so
/// the label that tells one export of a meeting from another is not the part cut off.
pub(crate) fn export_file_name(meeting_title: &str, source_label: &str) -> String {
    let mut title_stem = safe_file_stem(meeting_title);
    let longest_stem = safe_file_stem(&"x".repeat(1024)).len();
    let room = longest_stem.saturating_sub(" - ".len() + source_label.len());
    if title_stem.len() > room && room > 0 {
        let cut = (0..=room)
            .rev()
            .find(|&at| title_stem.is_char_boundary(at))
            .unwrap_or(0);
        title_stem.truncate(cut);
        title_stem.truncate(title_stem.trim_end().len());
    }
    let combined = format!("{title_stem} - {source_label}");
    let stem = safe_file_stem(&combined);
    format!("{stem}.md")
}

/// Ensures exported Markdown ends with a trailing newline.
pub(crate) fn export_markdown_body(text: &str) -> String {
    if text.ends_with('\n') {
        text.to_owned()
    } else {
        format!("{text}\n")
    }
}

/// What each copy format puts on the pasteboard.
pub(crate) fn copy_payload(text: String, format: CopyFormat) -> PasteboardPayload {
    match format {
        CopyFormat::Rich => {
            let rich = render_rich(&text);
            PasteboardPayload::Rich {
                html: rich.html,
                plain: rich.plain,
            }
        }
        CopyFormat::Markdown => PasteboardPayload::Plain(text),
    }
}

/// Writes straight to the path the Save panel returned, replacing what is there. No sibling
/// temporary file: the panel grants access to that one path only, and creating another file in
/// Documents, Desktop or Downloads can raise a folder permission prompt.
pub(crate) fn write_export(dest: &Path, bytes: &[u8]) -> AppResult<()> {
    fs::write(dest, bytes)
        .map_err(|err| AppError::Storage(format!("Could not save the exported file: {err}")))
}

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
    let store = Arc::clone(&state.store);
    let resolved = commands::blocking(move || resolve_note(&store, &meeting_id, &source)).await?;

    // Store lock is released before converting or touching the pasteboard.
    write_general_pasteboard(&app, copy_payload(resolved.text, format)).await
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
    let store = Arc::clone(&state.store);
    let resolved = commands::blocking(move || resolve_note(&store, &meeting_id, &source)).await?;

    let suggested_name = export_file_name(&resolved.meeting_title, &resolved.source_label);
    let content = export_markdown_body(&resolved.text);

    // Store lock is released; run the blocking Save panel and the write off the main thread.
    commands::blocking(move || {
        let picked = app
            .dialog()
            .file()
            .set_file_name(&suggested_name)
            .add_filter("Markdown", &["md"])
            .blocking_save_file();

        let Some(file_path) = picked else {
            return Ok(None);
        };
        let dest = file_path
            .into_path()
            .map_err(|err| AppError::Storage(format!("Could not use the chosen path: {err}")))?;
        write_export(&dest, content.as_bytes())?;
        let written_name = dest
            .file_name()
            .and_then(|name| name.to_str())
            .map(ToOwned::to_owned)
            .unwrap_or(suggested_name);
        Ok(Some(written_name))
    })
    .await
}
