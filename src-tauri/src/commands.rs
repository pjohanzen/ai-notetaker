//! IPC commands. Thin: each checks preconditions and calls one module.

use std::{path::PathBuf, sync::Arc};

use tauri::{AppHandle, Emitter, Manager, State, UserAttentionType};
use tokio::sync::Mutex;

use crate::{
    agenda::Agenda,
    audio,
    contracts::{
        AnchorDraft, ApiKey, AppError, AppResult, AudioRetention, ImportProgress, ImportStage,
        Meeting, MeetingDetail, MeetingStatus, ModelId, ModelInfo, OutsideRecording,
        PermissionReport, PermissionState, PrivacyPane, RecordingState, SearchHit, SecretId,
        SecretsStatus, Settings, SttBatchRequest, WebhookEvent, event,
    },
    copilot, detect,
    helper::ModelHelper,
    insights, llm, secrets,
    session::{Session, SttEngine},
    storage::Store,
    stt::{self, models::ModelStore},
    tray, watcher, webhooks,
};

const MAX_ENHANCED_TOKENS: u32 = 8_192;
const IMPORT_EXTENSIONS: [&str; 4] = ["mp3", "mp4", "m4a", "wav"];

pub struct AppState {
    pub store: Arc<Store>,
    pub audio_dir: PathBuf,
    pub session: Mutex<Option<Session>>,
    pub models: Arc<ModelStore>,
    pub whisper: Arc<ModelHelper>,
    pub voice: Arc<ModelHelper>,
    pub agenda: Agenda,
    /// Held while speakers are analyzed and meetings indexed, one at a time.
    pub insights: Mutex<()>,
}

/// Runs blocking work off the async threads.
pub async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| AppError::Storage(format!("A background task stopped: {error}")))?
}

impl AppState {
    fn recording_path(&self, meeting_id: &str) -> PathBuf {
        self.audio_dir.join(format!("{meeting_id}.m4a"))
    }

    pub(crate) async fn ensure_not_recording(&self, meeting_id: &str) -> AppResult<()> {
        match self.session.lock().await.as_ref() {
            Some(session) if session.meeting_id == meeting_id => Err(AppError::Busy(
                "Stop the recording before doing that.".into(),
            )),
            _ => Ok(()),
        }
    }
}

// ---------------------------------------------------------------- settings

#[tauri::command(async)]
pub fn get_settings(state: State<'_, AppState>) -> AppResult<Settings> {
    state.store.settings()
}

/// The privacy mode cannot change mid-recording: a live cloud stream would outlast it.
#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> AppResult<Settings> {
    // A shortcut another app holds is refused before anything is saved. Setting it waits for
    // the main thread, so no lock is held meanwhile: quitting takes the session lock there.
    let previous_hotkey = state.store.settings()?.global_hotkey;
    let hotkey_changed = previous_hotkey != settings.global_hotkey;
    if hotkey_changed {
        tray::set_hotkey(&app, settings.global_hotkey)?;
    }
    let result = save_settings_locked(&state, &settings).await;
    match result {
        Ok((before, saved)) => {
            apply_runtime_settings(&app, &saved);
            let search = |s: &Settings| {
                (
                    s.embedding_provider,
                    s.embedding_base_url.clone(),
                    s.embedding_model.clone(),
                )
            };
            if search(&before) != search(&saved) {
                insights::index_backlog(&app);
            }
            Ok(saved)
        }
        Err(error) => {
            if hotkey_changed && let Err(restore) = tray::set_hotkey(&app, previous_hotkey) {
                eprintln!("global shortcut: could not restore the previous one: {restore}");
            }
            Err(error)
        }
    }
}

/// Saves while no recording can start or stop. Returns the settings before and after.
async fn save_settings_locked(
    state: &AppState,
    settings: &Settings,
) -> AppResult<(Settings, Settings)> {
    let session = state.session.lock().await;
    let before = state.store.settings()?;
    if session.is_some() && before.privacy_mode != settings.privacy_mode {
        return Err(AppError::Busy(
            "Stop the recording before changing the privacy mode.".into(),
        ));
    }
    let saved = state.store.save_settings(settings)?;
    Ok((before, saved))
}

/// The parts of Settings that run in the background: the menu bar item, meeting detection, and
/// the watched vault folder. At startup and after every save. The shortcut is set apart, before
/// saving, because it can be refused.
pub(crate) fn apply_runtime_settings(app: &AppHandle, settings: &Settings) {
    tray::apply_settings(app, settings);
    detect::apply_settings(app, settings);
    // Stopping the old FSEvents stream waits for its thread: not on an async worker.
    let vault = settings.vault_path.clone().map(PathBuf::from);
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(watch) = app.try_state::<watcher::VaultWatch>()
            && let Err(error) = watch.retarget(vault.as_deref())
        {
            eprintln!("vault watcher: not watching the vault folder: {error}");
        }
    });
}

#[tauri::command(async)]
pub fn secrets_status() -> AppResult<SecretsStatus> {
    secrets::status()
}

/// `value: null` removes the key.
#[tauri::command(async)]
pub fn set_secret(id: SecretId, value: Option<String>) -> AppResult<SecretsStatus> {
    match value {
        Some(value) => secrets::save(id, &ApiKey::new(value.trim()))?,
        None => secrets::delete(id)?,
    }
    secrets::status()
}

// ---------------------------------------------------------------- meetings

#[tauri::command(async)]
pub fn list_meetings(state: State<'_, AppState>) -> AppResult<Vec<Meeting>> {
    state.store.list_meetings()
}

#[tauri::command(async)]
pub fn get_meeting(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> AppResult<MeetingDetail> {
    let (detail, edited_outside) = state.store.open_meeting(&id)?;
    if edited_outside {
        insights::notes_edited_outside(&app, id, detail.meeting.local_only);
    }
    Ok(detail)
}

#[tauri::command(async)]
pub fn rename_meeting(state: State<'_, AppState>, id: String, title: String) -> AppResult<Meeting> {
    state.store.rename_meeting(&id, &title)
}

#[tauri::command]
pub async fn delete_meeting(state: State<'_, AppState>, id: String) -> AppResult<()> {
    state.ensure_not_recording(&id).await?;
    state.store.delete_meeting(&id)
}

/// `base_raw_notes`: the raw notes the UI last read or saved. When the file holds other text,
/// it was edited in another app, and `Conflict` comes back with nothing written. `None` writes
/// over whatever is there.
#[tauri::command(async)]
pub fn save_raw_notes(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    raw_notes: String,
    anchors: Vec<AnchorDraft>,
    base_raw_notes: Option<String>,
) -> AppResult<()> {
    state
        .store
        .save_raw_notes_over(&id, &raw_notes, &anchors, base_raw_notes.as_deref())?;
    insights::notes_edited(&app, id);
    Ok(())
}

#[tauri::command(async)]
pub fn search_meetings(
    state: State<'_, AppState>,
    query: String,
    limit: u32,
) -> AppResult<Vec<SearchHit>> {
    state.store.search(&query, limit)
}

#[tauri::command]
pub async fn purge_audio(state: State<'_, AppState>, id: String) -> AppResult<Meeting> {
    state.ensure_not_recording(&id).await?;
    state.store.purge_audio(&id)
}

// --------------------------------------------------------------- recording

#[tauri::command(async)]
pub fn get_permissions() -> PermissionReport {
    audio::permissions()
}

#[tauri::command]
pub async fn request_permissions() -> AppResult<PermissionReport> {
    audio::request_permissions().await
}

#[tauri::command(async)]
pub fn open_privacy_settings(pane: PrivacyPane) -> AppResult<()> {
    audio::open_privacy_settings(pane)
}

#[tauri::command]
pub async fn recording_state(state: State<'_, AppState>) -> AppResult<RecordingState> {
    let session = state.session.lock().await;
    Ok(session.as_ref().map(Session::state).unwrap_or_default())
}

#[tauri::command]
pub async fn start_recording(
    app: AppHandle,
    title: Option<String>,
    event_id: Option<String>,
) -> AppResult<Meeting> {
    start_recording_now(&app, title, event_id).await
}

#[tauri::command]
pub async fn stop_recording(app: AppHandle) -> AppResult<Meeting> {
    stop_recording_now(&app).await
}

/// What the menu bar item and the global shortcut ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutsideRequest {
    /// Start, against a calendar event when one is given.
    Start {
        event_id: Option<String>,
    },
    Stop,
    /// Stop when recording, otherwise start.
    Toggle,
}

/// Starts or stops a recording for the menu bar item or the global shortcut, the same way the
/// window's buttons do, and tells the window with `recording-changed-outside`. Returns at once.
pub(crate) fn recording_from_outside(app: &AppHandle, request: OutsideRequest) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let recording = app.state::<AppState>().session.lock().await.is_some();
        let start = match request {
            OutsideRequest::Start { event_id } => Some(event_id),
            OutsideRequest::Stop => None,
            OutsideRequest::Toggle if recording => None,
            OutsideRequest::Toggle => Some(None),
        };
        let (result, started) = match start {
            Some(event_id) => (start_recording_now(&app, None, event_id).await, true),
            None => (stop_recording_now(&app).await, false),
        };
        let report = match result {
            Ok(meeting) => OutsideRecording {
                meeting: Some(meeting),
                recording: started,
                error: None,
            },
            Err(error) => OutsideRecording {
                meeting: None,
                recording: app.state::<AppState>().session.lock().await.is_some(),
                error: Some(error),
            },
        };
        if report.error.is_some()
            && let Some(window) = app.get_webview_window(crate::MAIN_WINDOW)
        {
            // The window says what went wrong and may be hidden: one Dock bounce, never focus.
            let _ = window.request_user_attention(Some(UserAttentionType::Informational));
        }
        let _ = app.emit(event::RECORDING_CHANGED_OUTSIDE, report);
    });
}

/// Starts a recording. Shared by the command and [`recording_from_outside`].
pub(crate) async fn start_recording_now(
    app: &AppHandle,
    title: Option<String>,
    event_id: Option<String>,
) -> AppResult<Meeting> {
    let state = app.state::<AppState>();
    let event = event_id.map(|id| state.agenda.event(&id)).transpose()?;
    let title = title.or_else(|| event.as_ref().map(|event| event.title.clone()));
    let mut session = state.session.lock().await;
    if session.is_some() {
        return Err(AppError::Busy("A recording is already running.".into()));
    }

    let mut allowed = audio::permissions();
    if [allowed.microphone, allowed.system_audio].contains(&PermissionState::NotDetermined) {
        allowed = audio::request_permissions().await?;
    }
    if allowed.microphone != PermissionState::Granted {
        return Err(AppError::MicrophoneDenied(
            "Allow microphone access in System Settings, then start again.".into(),
        ));
    }
    if matches!(
        allowed.system_audio,
        PermissionState::Denied | PermissionState::NotDetermined
    ) {
        return Err(AppError::SystemAudioDenied(
            "Allow system audio recording in System Settings, then start again.".into(),
        ));
    }

    let settings = state.store.settings()?;
    let meeting = state
        .store
        .create_meeting(title.as_deref(), MeetingStatus::Recording)?;
    if let Some(event) = &event
        && let Err(error) = state.store.link_event(&meeting.id, event)
    {
        // Recording matters more than the attendee list.
        eprintln!("calendar: could not link the event: {error}");
    }
    if let Err(error) = copilot::prepare_agenda(&state.store, &meeting.id, event.as_ref()) {
        eprintln!("copilot: could not prepare the agenda: {error}");
    }
    // Before capture starts, so detection never takes our own microphone for a meeting.
    detect::recording_started(app);
    let started = Session::start(
        app,
        state.store.clone(),
        &meeting,
        state.recording_path(&meeting.id),
        SttEngine::from_settings(&settings, &state),
    );
    match started {
        Ok(running) => {
            let _ = app.emit(event::RECORDING_STATE, running.state());
            *session = Some(running);
            drop(session);
            tray::refresh(app);
            Ok(meeting)
        }
        Err(error) => {
            detect::recording_stopped(app);
            // Nothing was captured, so leave no empty meeting behind.
            let _ = state.store.delete_meeting(&meeting.id);
            Err(error)
        }
    }
}

/// Stops the recording. Shared by the command and [`recording_from_outside`].
pub(crate) async fn stop_recording_now(app: &AppHandle) -> AppResult<Meeting> {
    let state = app.state::<AppState>();
    let running = state
        .session
        .lock()
        .await
        .take()
        .ok_or_else(|| AppError::NotFound("Nothing is recording.".into()))?;
    let meeting_id = running.meeting_id.clone();
    let _ = state
        .store
        .set_status(&meeting_id, MeetingStatus::Processing);
    let _ = app.emit(event::RECORDING_STATE, RecordingState::default());
    detect::recording_stopped(app);
    tray::refresh(app);

    let stopped = running.stop(state.store.clone()).await;
    match &stopped {
        Ok(_) => insights::process_meeting(app, meeting_id),
        Err(_) => {
            let _ = state.store.set_status(&meeting_id, MeetingStatus::Failed);
        }
    }
    stopped
}

// ------------------------------------------------------------------ import

/// Returns as soon as the meeting exists; `import-progress` events report the rest.
#[tauri::command]
pub async fn import_audio(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> AppResult<Meeting> {
    let source = PathBuf::from(path);
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !IMPORT_EXTENSIONS.contains(&extension.as_str()) {
        return Err(AppError::InvalidInput(
            "Only MP3, MP4, M4A and WAV files can be imported.".into(),
        ));
    }
    let settings = state.store.settings()?;
    let engine = SttEngine::from_settings(&settings, &state);
    let (provider, api_key, model) = engine.open()?;

    let title = source.file_stem().and_then(|stem| stem.to_str());
    let meeting = state
        .store
        .create_meeting(title, MeetingStatus::Processing)?;

    let store = state.store.clone();
    let dest = state.recording_path(&meeting.id);
    let id = meeting.id.clone();
    tauri::async_runtime::spawn(async move {
        let progress = |stage, message| {
            let _ = app.emit(
                event::IMPORT_PROGRESS,
                ImportProgress {
                    meeting_id: id.clone(),
                    stage,
                    message,
                },
            );
        };
        let work = async {
            progress(ImportStage::Converting, None);
            let duration_ms = stt::convert_to_m4a(&source, &dest).await?;
            progress(ImportStage::Transcribing, None);
            let segments = provider
                .transcribe_file(SttBatchRequest {
                    api_key,
                    model,
                    audio_path: dest.clone(),
                })
                .await?;
            store.insert_segments(&id, &segments)?;
            let duration_sec = u32::try_from(duration_ms / 1000).unwrap_or(0);
            store.finish_meeting(&id, duration_sec, Some(&dest))
        };
        match work.await {
            Ok(_) => {
                progress(ImportStage::Done, None);
                insights::process_meeting(&app, id.clone());
            }
            Err(error) => {
                let _ = std::fs::remove_file(&dest);
                let _ = store.set_status(&id, MeetingStatus::Failed);
                progress(ImportStage::Failed, Some(error.to_string()));
            }
        }
    });
    Ok(meeting)
}

// -------------------------------------------------------------- models

#[tauri::command(async)]
pub fn list_models(state: State<'_, AppState>) -> AppResult<Vec<ModelInfo>> {
    state.models.list()
}

/// Resolves when the model is installed; `model-progress` events report the rest.
#[tauri::command]
pub async fn download_model(
    app: AppHandle,
    state: State<'_, AppState>,
    id: ModelId,
) -> AppResult<Vec<ModelInfo>> {
    let report = Box::new(move |progress| {
        let _ = app.emit(event::MODEL_PROGRESS, progress);
    });
    state.models.download(id, report).await?;
    state.models.list()
}

#[tauri::command(async)]
pub fn cancel_model_download(state: State<'_, AppState>, id: ModelId) {
    state.models.cancel(id);
}

#[tauri::command]
pub async fn delete_model(state: State<'_, AppState>, id: ModelId) -> AppResult<Vec<ModelInfo>> {
    if state.session.lock().await.is_some() {
        return Err(AppError::Busy(
            "Stop the recording before deleting a model.".into(),
        ));
    }
    match id {
        ModelId::VoiceEmbedding => state.voice.stop(),
        _ => state.whisper.stop(),
    }
    state.models.delete(id)?;
    state.models.list()
}

// ------------------------------------------------------------- enhancement

#[tauri::command]
pub async fn enhance_notes(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    allow_cloud: bool,
) -> AppResult<MeetingDetail> {
    state.ensure_not_recording(&id).await?;
    let settings = state.store.settings_for(&[&id])?;
    let detail = insights::with_speaker_names(state.store.meeting(&id)?);
    let prompt = llm::build_prompt(&detail)?;
    let response = insights::complete(&settings, prompt, MAX_ENHANCED_TOKENS, allow_cloud).await?;
    let enhanced = llm::validate_response(&response, &detail)?;
    state.store.save_enhanced_notes(&id, &enhanced)?;
    // Only recordings finished under AfterEnhancement have audio_expires_at == None;
    // changing the setting later must never shorten the life of an older recording.
    if settings.audio_retention == AudioRetention::AfterEnhancement
        && detail.meeting.audio_path.is_some()
        && detail.meeting.audio_expires_at.is_none()
    {
        // Speaker analysis may still be reading the recording.
        let _running = state.insights.lock().await;
        state.store.purge_audio(&id)?;
    }
    insights::follow_up_enhancement(&app, id.clone(), allow_cloud);
    webhooks::dispatch_automatic(&app, WebhookEvent::MeetingEnhanced, &id, None);
    state.store.meeting(&id)
}
