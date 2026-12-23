//! The menu bar item. Owned by `tray-detection`.
//!
//! A template image that follows the menu bar's light or dark look, a second image and the
//! elapsed time while recording, and a menu: Start or Stop Recording, the privacy mode, the next
//! calendar event (one click starts it when it begins within [`TRAY_START_LEAD_MS`]), the open
//! detection prompt with Snooze and Dismiss, Show or Hide Window, and Quit. Start and stop go
//! through `commands::recording_from_outside`, the path the window's buttons use too.
//!
//! The optional global shortcut lives here as well: `global-hotkey` on Carbon
//! `RegisterEventHotKey`, which needs no Accessibility permission. Only the [`HotkeyPreset`]
//! letter keys are ever registered; a media key would need an event tap, and that permission.
//! The shortcut manager is created and changed on the main thread only.
//!
//! [`TRAY_START_LEAD_MS`]: crate::contracts::TRAY_START_LEAD_MS

use std::sync::Mutex;

use tauri::AppHandle;

use crate::contracts::{AppError, AppResult, HotkeyPreset, Settings};

/// Managed state: the item and the shortcut, once installed.
#[derive(Default)]
pub struct Tray {
    _hotkeys: Mutex<Option<(global_hotkey::GlobalHotKeyManager, HotkeyPreset)>>,
}

/// Creates the menu bar item when Settings has it on, and registers the shortcut when one is
/// chosen. Called once from `setup`, on the main thread.
pub fn install(app: &AppHandle) -> AppResult<()> {
    let _ = app;
    Err(AppError::NotImplemented("the menu bar item".into()))
}

/// Registers `preset` as the global shortcut in place of the current one, or removes it for
/// `None`. Runs on the main thread and waits for it, so it must not be called from the main
/// thread. Called before Settings are saved: `InvalidInput` when another app already holds the
/// shortcut, and the old one stays. Only key presses count, never releases or repeats.
pub fn set_hotkey(app: &AppHandle, preset: Option<HotkeyPreset>) -> AppResult<()> {
    let _ = (app, preset);
    Err(AppError::NotImplemented("the global shortcut".into()))
}

/// Shows or hides the item after Settings were saved, and refreshes it (the privacy mode may have
/// changed). The shortcut is `set_hotkey`'s. Any thread.
pub fn apply_settings(app: &AppHandle, settings: &Settings) {
    let _ = (app, settings);
}

/// Brings the title and menu up to date: recording and its time, privacy mode, next event,
/// detection prompt. Cheap, any thread, and a no-op before `install`.
pub fn refresh(app: &AppHandle) {
    let _ = app;
}

/// Removes the item and unregisters the shortcut. From `RunEvent::Exit`.
pub fn shutdown(app: &AppHandle) {
    let _ = app;
}
