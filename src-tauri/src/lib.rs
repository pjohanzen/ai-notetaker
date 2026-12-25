mod agenda;
pub mod audio;
pub mod calendar;
mod commands;
pub mod contracts;
mod copilot;
mod detect;
pub mod diagnostics;
pub mod dictation;
mod export;
pub mod helper;
mod importer;
mod inbox;
mod insights;
pub mod llm;
mod mcp;
pub mod memory;
pub mod privacy;
mod quit;
mod recipes;
mod retranscribe;
pub mod secrets;
mod session;
pub mod speakers;
pub mod storage;
pub mod stt;
mod tray;
mod watcher;
mod webhooks;

use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use tauri::{Emitter, Manager, RunEvent, WindowEvent};
use tokio::sync::Mutex;

use agenda::Agenda;
use commands::AppState;
use contracts::{QUIT_TRANSCRIPT_TIMEOUT_MS, VaultChange, VaultMeetingUpdated, event};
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

            let store = Arc::new(store);
            let settings = store.settings()?;
            app.manage(watcher::VaultWatch::new(
                Arc::clone(&store),
                vault_update_handler(app.handle()),
                vault_signal_handler(app.handle()),
            ));
            app.manage(AppState {
                store,
                audio_dir,
                session: Mutex::new(None),
                models: Arc::new(ModelStore::new(data_dir.join("models"))),
                whisper: Arc::new(ModelHelper::new(HelperKind::Whisper)),
                voice: Arc::new(ModelHelper::new(HelperKind::Voice)),
                agenda: Agenda::default(),
                insights: Mutex::new(()),
                echo_suppression: Arc::new(AtomicBool::new(settings.echo_suppression)),
                retranscribing: Mutex::new(None),
            });
            app.manage(copilot::CopilotHub::default());
            app.manage(tray::Tray::default());
            app.manage(detect::Detector::default());
            let dictation = dictation::Dictation::default();
            dictation.set_mic_starter(Arc::new(|frames| {
                audio::start_mic_stream(frames).map(|stream| {
                    Box::new(dictation::MicStreamBurst(stream)) as Box<dyn dictation::MicBurst>
                })
            }));
            app.manage(dictation);
            app.manage(inbox::Inbox);
            app.manage(quit::QuitGate);
            insights::index_backlog(app.handle());
            agenda::run(app.handle());
            // None of these is needed to take notes, so none of them stops the app starting.
            if let Err(error) = tray::install(app.handle()) {
                eprintln!("menu bar: no menu bar item: {error}");
            }
            if let Err(error) = detect::start(app.handle()) {
                eprintln!("detection: not listening for meetings: {error}");
            }
            if let Err(error) = quit::install(app.handle()) {
                eprintln!("quit: unsaved notes are not saved on Cmd+Q: {error}");
            }
            commands::apply_runtime_settings(app.handle(), None, &settings);
            Ok(())
        })
        .on_window_event(|window, event| {
            // With a menu bar item to come back to, closing the window may only hide it.
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.label() == MAIN_WINDOW
                && window
                    .try_state::<AppState>()
                    .and_then(|state| state.store.settings().ok())
                    .is_some_and(|settings| settings.closes_to_tray())
            {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::save_settings,
            commands::set_echo_suppression,
            commands::secrets_status,
            commands::set_secret,
            commands::list_meetings,
            commands::get_meeting,
            commands::rename_meeting,
            commands::delete_meeting,
            commands::save_raw_notes,
            commands::save_notes_copy,
            commands::search_meetings,
            commands::purge_audio,
            commands::list_spaces,
            commands::create_space,
            commands::rename_space,
            commands::delete_space,
            commands::set_space_default_recipe,
            commands::move_meeting,
            commands::list_glossary,
            commands::add_glossary_term,
            commands::update_glossary_term,
            commands::delete_glossary_term,
            commands::get_permissions,
            commands::request_permissions,
            commands::open_privacy_settings,
            commands::recording_state,
            commands::start_recording,
            commands::start_voice_memo,
            commands::stop_recording,
            commands::import_audio,
            commands::enhance_notes,
            retranscribe::retranscribe_meeting,
            inbox::inbox_status,
            inbox::import_existing_inbox_files,
            commands::apple_speech_status,
            commands::install_apple_speech_asset,
            diagnostics::get_health_report,
            diagnostics::export_redacted_diagnostics,
            dictation::voice_typing_status,
            dictation::request_accessibility_permission,
            dictation::start_voice_typing,
            dictation::stop_voice_typing,
            commands::list_models,
            commands::download_model,
            commands::cancel_model_download,
            commands::delete_model,
            insights::ask_memory,
            insights::memory_status,
            insights::update_memory,
            insights::list_commitments,
            insights::list_commitments_hub,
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
            agenda::join_meeting,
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
            detect::commands::meeting_detection,
            detect::commands::dismiss_meeting_detection,
            detect::commands::snooze_meeting_detection,
            export::commands::copy_note,
            export::commands::export_note,
            watcher::vault_status,
            quit::quit_flushed,
        ])
        .build(tauri::generate_context!())
        .expect("the app could not start");

    app.run(|app, event| match event {
        // The Dock icon brings back a window hidden by closing it.
        RunEvent::Reopen {
            has_visible_windows: false,
            ..
        } => {
            show_main_window(app);
        }
        RunEvent::ExitRequested { code, api, .. } => quit::exit_requested(app, code, &api),
        // Quitting mid-meeting must still finalize the recording file. Then everything that
        // runs in the background stops, listeners before the item that shows them.
        RunEvent::Exit => {
            if let Some(state) = app.try_state::<AppState>() {
                let store = state.store.clone();
                tauri::async_runtime::block_on(async {
                    if let Some(running) = state.session.lock().await.take() {
                        let limit = Duration::from_millis(QUIT_TRANSCRIPT_TIMEOUT_MS);
                        let _ = running.stop(store, Some(limit)).await;
                    }
                    state.whisper.stop();
                    state.voice.stop();
                });
            }
            detect::shutdown(app);
            inbox::shutdown(app);
            if let Some(dictation) = app.try_state::<dictation::Dictation>() {
                dictation.shutdown();
            }
            if let Some(watch) = app.try_state::<watcher::VaultWatch>() {
                watch.stop();
            }
            tray::shutdown(app);
        }
        _ => {}
    });
}

pub(crate) const MAIN_WINDOW: &str = "main";

/// Brings the window back and focuses it. Only for a click that asks for it.
pub(crate) fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Shows an outside edit in the window, and brings memory in step with it. The watcher never
/// embeds; `notes_edited_outside` never does for a Local-Only meeting.
fn vault_update_handler(app: &tauri::AppHandle) -> watcher::OnVaultUpdate {
    let app = app.clone();
    Arc::new(move |update: VaultMeetingUpdated| {
        let content_changed = update.title_changed || update.raw_changed || update.enhanced_changed;
        if update.change != VaultChange::Missing && content_changed {
            insights::notes_edited_outside(
                &app,
                update.meeting_id.clone(),
                update.meeting.local_only,
            );
        }
        let _ = app.emit(event::VAULT_MEETING_UPDATED, update);
    })
}

/// Tells the window when the vault folder goes away or comes back, and when its folders change.
fn vault_signal_handler(app: &tauri::AppHandle) -> watcher::OnVaultSignal {
    let app = app.clone();
    Arc::new(move |signal| {
        let _ = match signal {
            watcher::VaultSignal::Status(status) => app.emit(event::VAULT_STATUS, status),
            watcher::VaultSignal::FoldersChanged => app.emit(event::SPACES_CHANGED, ()),
        };
    })
}
