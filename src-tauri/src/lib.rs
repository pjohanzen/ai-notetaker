mod agenda;
pub mod audio;
pub mod calendar;
mod commands;
pub mod contracts;
mod copilot;
pub mod helper;
mod insights;
pub mod llm;
mod mcp;
pub mod memory;
pub mod privacy;
mod recipes;
pub mod secrets;
mod session;
pub mod speakers;
pub mod storage;
pub mod stt;
mod webhooks;

use std::sync::Arc;

use tauri::{Manager, RunEvent};
use tokio::sync::Mutex;

use agenda::Agenda;
use commands::AppState;
use helper::{HelperKind, ModelHelper};
use storage::Store;
use stt::models::ModelStore;

/// Serves a local model, or MCP over stdin and stdout, and returns true when this process
/// was started for that. Must run before anything creates a window.
pub fn run_as_helper() -> bool {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some(helper::HELPER_FLAG) => {}
        Some(contracts::MCP_STDIO_FLAG) => std::process::exit(mcp::run_stdio()),
        _ => return false,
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

/// An agenda written for a calendar event moves to its meeting when the recording starts.
/// Briefs only cover the next day, so one still unclaimed after a week never will be.
const UNCLAIMED_AGENDA_DAYS: i64 = 7;

fn unclaimed_agenda_cutoff(now: chrono::DateTime<chrono::Utc>) -> String {
    (now - chrono::Duration::days(UNCLAIMED_AGENDA_DAYS))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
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

            let store = Store::open(&data_dir.join(storage::DB_FILE_NAME), &audio_dir)?;
            for (task, result) in [
                ("recover interrupted meetings", store.recover_interrupted()),
                (
                    "purge expired audio",
                    store.purge_expired_audio(chrono::Utc::now()),
                ),
                (
                    "prune agendas of events that never became meetings",
                    store
                        .prune_event_agendas(&unclaimed_agenda_cutoff(chrono::Utc::now()))
                        .map(|pruned| u32::try_from(pruned).unwrap_or(u32::MAX)),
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
            app.manage(copilot::CopilotHub::default());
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
            mcp::commands::mcp_config,
            mcp::commands::test_mcp_server,
            recipes::commands::list_recipes,
            recipes::commands::create_recipe,
            recipes::commands::update_recipe,
            recipes::commands::delete_recipe,
            recipes::commands::run_recipe,
            recipes::commands::list_recipe_runs,
            recipes::commands::delete_recipe_run,
            webhooks::commands::list_webhooks,
            webhooks::commands::create_webhook,
            webhooks::commands::update_webhook,
            webhooks::commands::delete_webhook,
            webhooks::commands::rotate_webhook_secret,
            webhooks::commands::send_webhook,
            webhooks::commands::send_test_webhook,
            webhooks::commands::retry_webhook_delivery,
            webhooks::commands::list_webhook_deliveries,
            copilot::commands::agenda_items,
            copilot::commands::add_agenda_item,
            copilot::commands::update_agenda_item,
            copilot::commands::set_agenda_item_checked,
            copilot::commands::delete_agenda_item,
            copilot::commands::create_marker,
            copilot::commands::update_marker,
            copilot::commands::delete_marker,
            copilot::commands::list_markers,
            copilot::commands::copilot_context,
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
