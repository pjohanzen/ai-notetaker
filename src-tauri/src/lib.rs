mod agenda;
pub mod audio;
pub mod calendar;
mod commands;
pub mod contracts;
pub mod helper;
mod insights;
pub mod llm;
pub mod memory;
pub mod privacy;
pub mod secrets;
mod session;
pub mod speakers;
pub mod storage;
pub mod stt;

use std::sync::Arc;

use tauri::{Manager, RunEvent};
use tokio::sync::Mutex;

use agenda::Agenda;
use commands::AppState;
use helper::{HelperKind, ModelHelper};
use storage::Store;
use stt::models::ModelStore;

/// Serves a local model and returns true when this process was started as a helper. Must
/// run before anything creates a window.
pub fn run_as_helper() -> bool {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some(helper::HELPER_FLAG) {
        return false;
    }
    let handler = match args.next().as_deref().and_then(HelperKind::from_name) {
        Some(HelperKind::Whisper) => stt::whisper::helper_handler(),
        Some(HelperKind::Voice) => speakers::helper_handler(),
        None => return true,
    };
    if let Err(error) = helper::serve(handler) {
        eprintln!("model helper: {error}");
    }
    true
}

pub fn run() {
    // reqwest and tokio-tungstenite share this one TLS backend.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            let audio_dir = app.path().app_cache_dir()?.join("audio");
            std::fs::create_dir_all(&data_dir)?;
            std::fs::create_dir_all(&audio_dir)?;

            let store = Store::open(&data_dir.join("notetaker.sqlite3"), &audio_dir)?;
            for (task, result) in [
                ("recover interrupted meetings", store.recover_interrupted()),
                (
                    "purge expired audio",
                    store.purge_expired_audio(chrono::Utc::now()),
                ),
            ] {
                if let Err(error) = result {
                    eprintln!("startup: could not {task}: {error}");
                }
            }

            app.manage(AppState {
                store: Arc::new(store),
                audio_dir,
                session: Mutex::new(None),
                models: Arc::new(ModelStore::new(data_dir.join("models"))),
                whisper: Arc::new(ModelHelper::new(HelperKind::Whisper)),
                voice: Arc::new(ModelHelper::new(HelperKind::Voice)),
                agenda: Agenda::default(),
                insights: Mutex::new(()),
            });
            insights::index_backlog(app.handle());
            agenda::run(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::save_settings,
            commands::secrets_status,
            commands::set_secret,
            commands::list_meetings,
            commands::get_meeting,
            commands::rename_meeting,
            commands::delete_meeting,
            commands::save_raw_notes,
            commands::search_meetings,
            commands::purge_audio,
            commands::get_permissions,
            commands::request_permissions,
            commands::open_privacy_settings,
            commands::recording_state,
            commands::start_recording,
            commands::stop_recording,
            commands::import_audio,
            commands::enhance_notes,
            commands::list_models,
            commands::download_model,
            commands::cancel_model_download,
            commands::delete_model,
            insights::ask_memory,
            insights::memory_status,
            insights::update_memory,
            insights::list_commitments,
            insights::create_commitment,
            insights::update_commitment,
            insights::set_commitment_status,
            insights::delete_commitment,
            insights::list_speakers,
            insights::assign_speaker,
            insights::clear_speaker,
            insights::dismiss_speaker,
            insights::rename_speaker,
            insights::merge_speakers,
            insights::delete_speaker,
            insights::delete_voiceprints,
            agenda::get_calendar_permission,
            agenda::request_calendar_permission,
            agenda::upcoming_events,
            agenda::event_brief,
        ])
        .build(tauri::generate_context!())
        .expect("the app could not start");

    app.run(|app, event| {
        // Quitting mid-meeting must still finalize the recording file.
        if let RunEvent::Exit = event
            && let Some(state) = app.try_state::<AppState>()
        {
            let store = state.store.clone();
            tauri::async_runtime::block_on(async {
                if let Some(running) = state.session.lock().await.take() {
                    let _ = running.stop(store).await;
                }
                state.whisper.stop();
                state.voice.stop();
            });
        }
    });
}
