//! Opt-in local Voice Typing. Phase 6 Cycle 0 stubs; owned by the Voice Typing worker.
//!
//! Nothing here prompts for Accessibility from a status check. The user turns Voice Typing on
//! explicitly, and only then may macOS be asked for Accessibility.

use tauri::{AppHandle, State};

use crate::{
    commands::AppState,
    contracts::{AppError, AppResult, Settings, VoiceTypingHealth, VoiceTypingHealthStatus},
};

/// Managed state for the Voice Typing controller. Cycle 0 holds no session.
#[derive(Default)]
pub struct Dictation;

/// Status for Settings and the health report. Never prompts for Accessibility.
pub fn health(settings: &Settings) -> VoiceTypingHealth {
    let engine = settings
        .voice_typing_engine
        .unwrap_or(settings.local_stt_engine);
    if !settings.voice_typing_enabled {
        return VoiceTypingHealth {
            enabled: false,
            accessibility_granted: false,
            status: VoiceTypingHealthStatus::Disabled,
            engine,
            hotkey: None,
            mode: settings.voice_typing_mode,
        };
    }
    let accessibility_granted = check_accessibility_no_prompt();
    VoiceTypingHealth {
        enabled: true,
        accessibility_granted,
        status: if accessibility_granted {
            VoiceTypingHealthStatus::Ready
        } else {
            VoiceTypingHealthStatus::ClipboardFallback
        },
        engine,
        hotkey: settings.voice_typing_hotkey,
        mode: settings.voice_typing_mode,
    }
}

/// Whether this process already has Accessibility access, without prompting.
/// Cycle 0 stub; the real `AXIsProcessTrusted` check lands with the Voice Typing worker.
pub fn check_accessibility_no_prompt() -> bool {
    false
}

#[tauri::command]
pub async fn voice_typing_status(state: State<'_, AppState>) -> AppResult<VoiceTypingHealth> {
    let settings = state.store.settings()?;
    Ok(health(&settings))
}

#[tauri::command]
pub async fn request_accessibility_permission() -> AppResult<bool> {
    Err(AppError::NotImplemented(
        "request_accessibility_permission".into(),
    ))
}

#[tauri::command]
pub async fn start_voice_typing(app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    let _ = (app, state);
    Err(AppError::NotImplemented("start_voice_typing".into()))
}

#[tauri::command]
pub async fn stop_voice_typing(app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    let _ = (app, state);
    Err(AppError::NotImplemented("stop_voice_typing".into()))
}
