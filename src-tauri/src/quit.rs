//! Saves unsaved notes before the app quits, however it is asked to. Owned by
//! `hardening-quit-export-watcher`.
//!
//! Cmd+Q, the Dock and logging out end in AppKit's `terminate:`, which Tauri does not report until
//! the web view is gone, so this answers `applicationShouldTerminate:` itself. `AppHandle::exit`,
//! which the menu bar item uses, goes through `RunEvent::ExitRequested`. Both wait for the window
//! to call `quit_flushed`, at most `QUIT_FLUSH_TIMEOUT_MS`.

use tauri::{AppHandle, ExitRequestApi, State};

use crate::contracts::{AppError, AppResult};

/// Managed state.
#[derive(Default)]
pub struct QuitGate;

/// From `setup`, on the main thread.
pub fn install(_app: &AppHandle) -> AppResult<()> {
    Ok(())
}

/// From `RunEvent::ExitRequested`. `code` is `None` when the last window closed by itself, which
/// it only does after saving.
pub fn exit_requested(_app: &AppHandle, _code: Option<i32>, _api: &ExitRequestApi) {}

/// The window has saved what it could. An old or unknown token does nothing.
#[tauri::command(async)]
pub fn quit_flushed(_gate: State<'_, QuitGate>, _token: u32) -> AppResult<()> {
    Err(AppError::NotImplemented("quit_flushed".into()))
}
