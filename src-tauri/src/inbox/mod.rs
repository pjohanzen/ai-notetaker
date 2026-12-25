//! The Audio Inbox: a folder whose new audio files become meetings. Owned by `audio-inbox`.
//!
//! `engine` holds the rules and `runner` the thread they run on. Here they meet the app.

mod engine;
mod files;
#[cfg(test)]
mod qa4_tests;
mod readiness;
pub(crate) mod records;
mod runner;
#[cfg(test)]
mod tests;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, atomic::AtomicBool, mpsc},
    time::Duration,
};

use tauri::{AppHandle, Emitter, Manager, State};

use engine::{Engine, EngineSettings, Host, Import, Timing};
use runner::{Message, Runner};

use crate::{
    commands::{self, AppState},
    contracts::{AppError, AppResult, InboxState, InboxStatus, Meeting, Settings, event},
    importer::OpenedStt,
    session::SttEngine,
};

/// How long a command waits for the inbox. When it is reading a long file, the status follows as
/// an event.
const REPLY_WAIT: Duration = Duration::from_secs(5);

/// Managed state.
#[derive(Default)]
pub struct Inbox;

/// Managed from the first time Settings are applied.
struct Running {
    runner: Runner,
    status: Arc<Mutex<InboxStatus>>,
}

fn off() -> InboxStatus {
    InboxStatus {
        state: InboxState::Off,
        waiting: 0,
        existing: 0,
        message: None,
        recent: Vec::new(),
    }
}

fn lock(status: &Mutex<InboxStatus>) -> MutexGuard<'_, InboxStatus> {
    status
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// At startup, with no `before`, and after every save of Settings. Returns at once. When a save
/// turns the inbox on or points it at another folder, the files already there are left alone.
pub fn apply_settings(app: &AppHandle, before: Option<&Settings>, settings: &Settings) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    // Recorded now, not on the inbox's thread: the app may quit before that runs.
    engine::note_save(&state.store, before, settings);
    if app.try_state::<Running>().is_none()
        && let Err(error) = start(app, &state)
    {
        eprintln!("inbox: {error}");
    }
    if let Some(running) = app.try_state::<Running>() {
        running.runner.send(Message::SettingsChanged);
    }
}

fn start(app: &AppHandle, state: &AppState) -> AppResult<()> {
    let (sender, messages) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let status = Arc::new(Mutex::new(off()));
    let host = AppHost {
        app: app.clone(),
        sender: sender.clone(),
        status: Arc::clone(&status),
    };
    let engine = Engine::new(
        host,
        Arc::clone(&state.store),
        state.audio_dir.clone(),
        Timing::default(),
        Arc::clone(&stop),
    );
    let runner = Runner::spawn(engine, sender, messages, stop)?;
    app.manage(Running { runner, status });
    Ok(())
}

/// A recording started or stopped: imports wait while one runs.
pub fn recording_changed(app: &AppHandle) {
    if let Some(running) = app.try_state::<Running>() {
        running.runner.send(Message::RecordingChanged);
    }
}

/// From `RunEvent::Exit`. Must not wait for an import.
pub fn shutdown(app: &AppHandle) {
    if let Some(running) = app.try_state::<Running>() {
        running.runner.shutdown();
    }
}

struct AppHost {
    app: AppHandle,
    sender: mpsc::Sender<Message>,
    status: Arc<Mutex<InboxStatus>>,
}

impl Host for AppHost {
    fn recording(&self) -> bool {
        // Held while a recording starts or stops, which counts.
        self.app
            .state::<AppState>()
            .session
            .try_lock()
            .map_or(true, |session| session.is_some())
    }

    fn open_engine(&self, settings: &EngineSettings) -> AppResult<OpenedStt> {
        let state = self.app.state::<AppState>();
        let settings = settings.settings();
        SttEngine::from_settings(settings, &state).open_with(state.store.stt_hints(settings)?)
    }

    fn recording_path(&self, meeting_id: &str) -> PathBuf {
        self.app.state::<AppState>().recording_path(meeting_id)
    }

    fn start_import(&mut self, import: Import) {
        let (app, sender) = (self.app.clone(), self.sender.clone());
        tauri::async_runtime::spawn(async move {
            let Import {
                meeting_id,
                source,
                dest,
                opened,
            } = import;
            let result = commands::import_into(&app, &meeting_id, &source, &dest, opened)
                .await
                .map(drop);
            let _ = sender.send(Message::Finished(result));
        });
    }

    fn meeting_added(&self, meeting: &Meeting) {
        let _ = self.app.emit(event::MEETING_ADDED, meeting);
    }

    fn status_changed(&self, status: &InboxStatus) {
        lock(&self.status).clone_from(status);
        let _ = self.app.emit(event::INBOX_STATUS, status);
    }
}

fn current(app: &AppHandle) -> InboxStatus {
    let Some(running) = app.try_state::<Running>() else {
        return off();
    };
    let mut status = lock(&running.status).clone();
    // A meeting may have been deleted since the status went out.
    if let Some(state) = app.try_state::<AppState>()
        && let Ok(recent) = state.store.inbox_recent()
    {
        status.recent = recent;
    }
    status
}

/// The inbox status for the health report, without an IPC call.
#[allow(dead_code)] // Used by diagnostics::get_health_report in a later Phase 5 cycle.
pub(crate) fn current_status(app: &AppHandle) -> InboxStatus {
    current(app)
}

#[tauri::command(async)]
pub fn inbox_status(app: AppHandle, _inbox: State<'_, Inbox>) -> AppResult<InboxStatus> {
    Ok(current(&app))
}

/// Imports the files that were in the folder when the inbox was turned on.
#[tauri::command(async)]
pub fn import_existing_inbox_files(
    app: AppHandle,
    _inbox: State<'_, Inbox>,
) -> AppResult<InboxStatus> {
    let Some(running) = app.try_state::<Running>() else {
        return Err(AppError::NotFound("The Audio Inbox is not running.".into()));
    };
    let (reply, answered) = mpsc::channel();
    running.runner.send(Message::ImportExisting(reply));
    let _ = answered.recv_timeout(REPLY_WAIT);
    Ok(current(&app))
}
