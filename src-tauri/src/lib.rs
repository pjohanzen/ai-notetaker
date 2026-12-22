pub mod audio;
mod commands;
pub mod contracts;
pub mod llm;
pub mod secrets;
mod session;
pub mod storage;
pub mod stt;

use std::sync::Arc;

use tauri::{Manager, RunEvent};
use tokio::sync::Mutex;

use commands::AppState;
use storage::Store;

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
            });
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
            });
        }
    });
}
