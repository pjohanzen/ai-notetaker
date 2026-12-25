//! IPC commands. Thin: each checks preconditions and calls one module.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use tauri::{AppHandle, Emitter, Manager, State, UserAttentionType};
use tokio::sync::Mutex;

use crate::{
    agenda::{self, Agenda},
    audio,
    contracts::{
        AnchorDraft, ApiKey, AppError, AppResult, AppleSpeechStatus, AudioLayout, AudioRetention,
        CaptureMode, GlossaryDraft, GlossaryTerm, ImportProgress, ImportStage, Meeting,
        MeetingDetail, MeetingKind, MeetingStatus, ModelId, ModelInfo, NewMeeting,
        OutsideRecording, PermissionReport, PermissionState, PrivacyPane, RecordingState,
        SearchHit, SecretId, SecretsStatus, Settings, Space, WebhookEvent, event,
    },
    copilot, detect, dictation,
    helper::ModelHelper,
    importer, inbox, insights, llm, secrets,
    session::{Session, SttEngine},
    storage::Store,
    stt::{self, models::ModelStore},
    tray, watcher, webhooks,
};

const MAX_ENHANCED_TOKENS: u32 = 8_192;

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
    /// The speaker-bleed switch, read by a running recording.
    pub echo_suppression: Arc<AtomicBool>,
    /// The meeting whose audio is being transcribed again. Its audio must stay until then.
    pub retranscribing: Mutex<Option<String>>,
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
    pub(crate) fn recording_path(&self, meeting_id: &str) -> PathBuf {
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

    /// For what would take a meeting's audio or file away.
    pub(crate) async fn ensure_audio_unused(&self, meeting_id: &str) -> AppResult<()> {
        self.ensure_not_recording(meeting_id).await?;
        if self.retranscribing.lock().await.as_deref() == Some(meeting_id) {
            return Err(AppError::Busy(
                "This meeting is being transcribed again. Try once that is done.".into(),
            ));
        }
        Ok(())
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
    let previous = state.store.settings()?;
    let previous_hotkey = previous.global_hotkey;
    let hotkey_changed = previous_hotkey != settings.global_hotkey;
    if hotkey_changed {
        tray::set_hotkey(&app, settings.global_hotkey)?;
    }
    let previous_voice_typing = dictation::registered_hotkey(&previous);
    let next_voice_typing = dictation::registered_hotkey(&settings);
    let voice_typing_changed = previous_voice_typing != next_voice_typing;
    if voice_typing_changed
        && let Err(error) = tray::set_voice_typing_hotkey(&app, next_voice_typing)
    {
        if hotkey_changed && let Err(restore) = tray::set_hotkey(&app, previous_hotkey) {
            eprintln!("global shortcut: could not restore the previous one: {restore}");
        }
        return Err(error);
    }
    let result = save_settings_locked(&state, &settings).await;
    match result {
        Ok((before, saved)) => {
            apply_runtime_settings(&app, Some(&before), &saved);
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
            if voice_typing_changed
                && let Err(restore) = tray::set_voice_typing_hotkey(&app, previous_voice_typing)
            {
                eprintln!("voice typing shortcut: could not restore the previous one: {restore}");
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

/// The parts of Settings that run in the background: the menu bar item, meeting detection, the
/// speaker-bleed switch, the Audio Inbox, and the watched vault folder. At startup, with no
/// `before`, and after every save. The shortcut is set apart, before saving, because it can be
/// refused.
pub(crate) fn apply_runtime_settings(
    app: &AppHandle,
    before: Option<&Settings>,
    settings: &Settings,
) {
    tray::apply_settings(app, settings);
    detect::apply_settings(app, settings);
    app.state::<AppState>()
        .echo_suppression
        .store(settings.echo_suppression, Ordering::Relaxed);
    inbox::apply_settings(app, before, settings);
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

/// The quick switch beside a recording. Works at once, and stays set for the next one.
#[tauri::command]
pub async fn set_echo_suppression(
    state: State<'_, AppState>,
    enabled: bool,
) -> AppResult<Settings> {
    let _session = state.session.lock().await;
    let mut settings = state.store.settings()?;
    settings.echo_suppression = enabled;
    let saved = state.store.save_settings(&settings)?;
    state.echo_suppression.store(enabled, Ordering::Relaxed);
    Ok(saved)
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
    state.ensure_audio_unused(&id).await?;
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

/// For quitting while the file was changed in another app, or cannot be written over.
#[tauri::command(async)]
pub fn save_notes_copy(
    state: State<'_, AppState>,
    id: String,
    raw_notes: String,
) -> AppResult<String> {
    state.store.save_notes_copy(&id, &raw_notes)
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
    state.ensure_audio_unused(&id).await?;
    state.store.purge_audio(&id)
}

// ------------------------------------------------------- spaces and glossary

#[tauri::command(async)]
pub fn list_spaces(state: State<'_, AppState>) -> AppResult<Vec<Space>> {
    state.store.list_spaces()
}

#[tauri::command(async)]
pub fn create_space(state: State<'_, AppState>, path: String) -> AppResult<Space> {
    state.store.create_space(&path)
}

/// Refused while a meeting in it records.
#[tauri::command]
pub async fn rename_space(
    state: State<'_, AppState>,
    path: String,
    name: String,
) -> AppResult<Space> {
    // Held, so that no recording starts in the folder meanwhile.
    let session = state.session.lock().await;
    if let Some(session) = session.as_ref() {
        let recording = state.store.meeting_space(&session.meeting_id)?;
        if recording == path || recording.starts_with(&format!("{path}/")) {
            return Err(AppError::Busy(
                "Stop the recording in this Space before renaming it.".into(),
            ));
        }
    }
    state.store.rename_space(&path, &name)
}

#[tauri::command(async)]
pub fn delete_space(state: State<'_, AppState>, path: String) -> AppResult<()> {
    state.store.delete_space(&path)
}

#[tauri::command(async)]
pub fn set_space_default_recipe(
    state: State<'_, AppState>,
    path: String,
    recipe_id: Option<String>,
) -> AppResult<Space> {
    state
        .store
        .set_space_default_recipe(&path, recipe_id.as_deref())
}

/// `space`: empty for the vault folder itself.
#[tauri::command]
pub async fn move_meeting(
    state: State<'_, AppState>,
    id: String,
    space: String,
) -> AppResult<Meeting> {
    state.ensure_not_recording(&id).await?;
    state.store.move_meeting(&id, &space)
}

#[tauri::command(async)]
pub fn list_glossary(state: State<'_, AppState>) -> AppResult<Vec<GlossaryTerm>> {
    state.store.list_glossary()
}

#[tauri::command(async)]
pub fn add_glossary_term(
    state: State<'_, AppState>,
    draft: GlossaryDraft,
) -> AppResult<GlossaryTerm> {
    state.store.add_glossary_term(&draft)
}

#[tauri::command(async)]
pub fn update_glossary_term(
    state: State<'_, AppState>,
    id: String,
    draft: GlossaryDraft,
) -> AppResult<GlossaryTerm> {
    state.store.update_glossary_term(&id, &draft)
}

#[tauri::command(async)]
pub fn delete_glossary_term(state: State<'_, AppState>, id: String) -> AppResult<()> {
    state.store.delete_glossary_term(&id)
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
    space: Option<String>,
) -> AppResult<Meeting> {
    start_recording_now(&app, title, event_id, space).await
}

/// Starts a quick microphone-only voice memo.
#[tauri::command]
pub async fn start_voice_memo(app: AppHandle, space: Option<String>) -> AppResult<Meeting> {
    start_voice_memo_now(&app, space).await
}

/// Resolves where a voice memo goes: an explicit Space wins, then the configured default, then
/// the vault folder itself (`None`).
pub(crate) fn resolve_voice_memo_space(
    explicit: Option<String>,
    configured: &str,
) -> Option<String> {
    let explicit = explicit
        .as_deref()
        .map(str::trim)
        .filter(|space| !space.is_empty());
    let configured = configured.trim();
    explicit
        .or_else(|| (!configured.is_empty()).then_some(configured))
        .map(str::to_owned)
}

/// Voice memos need microphone access only: never `SystemAudioDenied`.
fn ensure_voice_memo_microphone(microphone: PermissionState) -> AppResult<()> {
    if microphone != PermissionState::Granted {
        return Err(AppError::MicrophoneDenied(
            "Allow microphone access in System Settings, then start a voice memo again.".into(),
        ));
    }
    Ok(())
}

/// Starts a voice memo. Shared by the command and [`recording_from_outside`].
pub(crate) async fn start_voice_memo_now(
    app: &AppHandle,
    space: Option<String>,
) -> AppResult<Meeting> {
    let state = app.state::<AppState>();
    let mut session = state.session.lock().await;
    if session.is_some() {
        return Err(AppError::Busy("A recording is already running.".into()));
    }

    // Microphone only: a voice memo never needs or asks for system audio permission.
    let mut microphone = audio::permissions().microphone;
    if microphone == PermissionState::NotDetermined {
        microphone = audio::request_mic_permission().await?;
    }
    ensure_voice_memo_microphone(microphone)?;

    let settings = state.store.settings()?;
    let hints = state.store.stt_hints(&settings)?;
    let resolved_space = resolve_voice_memo_space(space, &settings.voice_memo_space);
    let title = format!(
        "Voice Memo {}",
        chrono::Local::now().format("%Y-%m-%d %H:%M")
    );
    let meeting = state.store.create_meeting_in(
        Some(&title),
        MeetingStatus::Recording,
        &NewMeeting {
            space: resolved_space,
            local_only: false,
            audio_layout: AudioLayout::Mixed,
            kind: MeetingKind::VoiceMemo,
        },
    )?;
    // Before capture starts, so detection never takes our own microphone for a meeting.
    detect::recording_started(app);
    let started = Session::start(
        app,
        state.store.clone(),
        &meeting,
        state.recording_path(&meeting.id),
        SttEngine::from_settings(&settings, &state),
        hints,
        Arc::clone(&state.echo_suppression),
        CaptureMode::MicOnly,
    );
    match started {
        Ok(running) => {
            let _ = app.emit(event::RECORDING_STATE, running.state());
            *session = Some(running);
            drop(session);
            tray::refresh(app);
            inbox::recording_changed(app);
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
    /// Start against a calendar event, then open its call. When the recording cannot start the
    /// call is not opened either: its window would hide the reason.
    JoinAndStart {
        event_id: String,
    },
    Stop,
    /// Stop when recording, otherwise start.
    Toggle,
    /// Start a microphone-only voice memo.
    StartVoiceMemo,
}

/// Starts or stops a recording for the menu bar item or the global shortcut, the same way the
/// window's buttons do, and tells the window with `recording-changed-outside`. Returns at once.
pub(crate) fn recording_from_outside(app: &AppHandle, request: OutsideRequest) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let recording = app.state::<AppState>().session.lock().await.is_some();
        let mut join = None;
        let action = match request {
            OutsideRequest::Start { event_id } => Some(event_id),
            OutsideRequest::JoinAndStart { event_id } => {
                join = Some(event_id.clone());
                Some(Some(event_id))
            }
            OutsideRequest::Stop => None,
            OutsideRequest::Toggle if recording => None,
            OutsideRequest::Toggle => Some(None),
            OutsideRequest::StartVoiceMemo => {
                let result = start_voice_memo_now(&app, None).await;
                let report = match result {
                    Ok(meeting) => OutsideRecording {
                        meeting: Some(meeting),
                        recording: true,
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
                    let _ = window.request_user_attention(Some(UserAttentionType::Informational));
                }
                let _ = app.emit(event::RECORDING_CHANGED_OUTSIDE, report);
                return;
            }
        };
        let (result, started) = match action {
            Some(event_id) => (start_recording_now(&app, None, event_id, None).await, true),
            None => (stop_recording_now(&app).await, false),
        };
        if let (Ok(_), Some(event_id)) = (&result, join)
            && let Err(error) = agenda::join(&app, event_id).await
        {
            // The recording runs. The user still has the invitation itself.
            eprintln!("calendar: could not open the call: {error}");
        }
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
    space: Option<String>,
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
    let hints = state.store.stt_hints(&settings)?;
    let meeting = state.store.create_meeting_in(
        title.as_deref(),
        MeetingStatus::Recording,
        &NewMeeting {
            space,
            local_only: false,
            audio_layout: AudioLayout::MeOthers,
            kind: Default::default(),
        },
    )?;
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
        hints,
        Arc::clone(&state.echo_suppression),
        CaptureMode::Meeting,
    );
    match started {
        Ok(running) => {
            let _ = app.emit(event::RECORDING_STATE, running.state());
            *session = Some(running);
            drop(session);
            tray::refresh(app);
            inbox::recording_changed(app);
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

    let stopped = running.stop(state.store.clone(), None).await;
    inbox::recording_changed(app);
    match &stopped {
        Ok(_) => insights::process_meeting(app, meeting_id),
        Err(_) => {
            let _ = state.store.set_status(&meeting_id, MeetingStatus::Failed);
        }
    }
    stopped
}

// ------------------------------------------------------------------ import

/// Returns as soon as the meeting exists; `import-progress` events report the rest. `space`: where
/// the meeting goes, or the vault folder itself.
#[tauri::command]
pub async fn import_audio(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    space: Option<String>,
) -> AppResult<Meeting> {
    let source = PathBuf::from(path);
    importer::check_importable(&source)?;
    let settings = state.store.settings()?;
    let opened =
        SttEngine::from_settings(&settings, &state).open_with(state.store.stt_hints(&settings)?)?;

    let title = source.file_stem().and_then(|stem| stem.to_str());
    let meeting = state.store.create_meeting_in(
        title,
        MeetingStatus::Processing,
        &NewMeeting {
            space,
            ..NewMeeting::default()
        },
    )?;

    let dest = state.recording_path(&meeting.id);
    let id = meeting.id.clone();
    tauri::async_runtime::spawn(async move {
        import_into(&app, &id, &source, &dest, opened).await.ok();
    });
    Ok(meeting)
}

/// Runs an import into a meeting that exists, reports it with `import-progress`, and lets what
/// follows a finished meeting begin. Shared by the command and the Audio Inbox.
pub(crate) async fn import_into(
    app: &AppHandle,
    meeting_id: &str,
    source: &Path,
    dest: &Path,
    opened: importer::OpenedStt,
) -> AppResult<Meeting> {
    let progress = |stage, message| {
        let _ = app.emit(
            event::IMPORT_PROGRESS,
            ImportProgress {
                meeting_id: meeting_id.to_owned(),
                stage,
                message,
            },
        );
    };
    let store = Arc::clone(&app.state::<AppState>().store);
    let result = importer::run(&store, meeting_id, source, dest, opened, &|stage| {
        progress(stage, None);
    })
    .await;
    match &result {
        Ok(_) => {
            progress(ImportStage::Done, None);
            insights::process_meeting(app, meeting_id.to_owned());
        }
        Err(error) => progress(ImportStage::Failed, Some(error.to_string())),
    }
    result
}

// --------------------------------------------------------- Apple Speech

/// Whether Apple Speech can transcribe for `language` on this Mac.
#[tauri::command]
pub async fn apple_speech_status(language: Option<String>) -> AppResult<AppleSpeechStatus> {
    blocking(move || {
        let language = stt::check_language(language.as_deref())?;
        Ok(stt::apple_speech::status(language))
    })
    .await
}

/// Downloads the Apple Speech model for `language`. Not implemented yet.
#[tauri::command]
pub async fn install_apple_speech_asset(language: Option<String>) -> AppResult<AppleSpeechStatus> {
    let language = stt::check_language(language.as_deref())?;
    stt::apple_speech::install_asset(language).await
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
    let prompt = llm::build_prompt(&detail, &state.store.list_glossary()?)?;
    let response = insights::complete(&settings, prompt, MAX_ENHANCED_TOKENS, allow_cloud).await?;
    let enhanced = llm::parse_enhanced(&response, &detail)?;
    state.store.save_enhanced(&id, &enhanced)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_memo_space_uses_explicit_then_configured_then_vault_root() {
        assert_eq!(
            resolve_voice_memo_space(Some("Clients/Acme".into()), "Voice Memos"),
            Some("Clients/Acme".into())
        );
        assert_eq!(
            resolve_voice_memo_space(None, "Voice Memos"),
            Some("Voice Memos".into())
        );
        assert_eq!(
            resolve_voice_memo_space(Some("  ".into()), "Voice Memos"),
            Some("Voice Memos".into())
        );
        assert_eq!(resolve_voice_memo_space(None, ""), None);
        assert_eq!(resolve_voice_memo_space(Some("".into()), "  "), None);
    }

    #[test]
    fn voice_memo_permission_failures_are_never_system_audio_denied() {
        assert!(ensure_voice_memo_microphone(PermissionState::Granted).is_ok());
        for microphone in [
            PermissionState::Denied,
            PermissionState::NotDetermined,
            PermissionState::Unknown,
        ] {
            let error = ensure_voice_memo_microphone(microphone).unwrap_err();
            assert!(
                matches!(error, AppError::MicrophoneDenied(_)),
                "{microphone:?}: {error}"
            );
            assert!(!matches!(error, AppError::SystemAudioDenied(_)));
        }
    }
}
