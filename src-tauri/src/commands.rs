//! IPC commands. Thin: each checks preconditions and calls one module.

use std::{path::PathBuf, sync::Arc};

use tauri::{AppHandle, Emitter, State};
use tokio::sync::Mutex;

use crate::{
    audio,
    contracts::{
        AnchorDraft, ApiKey, AppError, AppResult, AudioRetention, ImportProgress, ImportStage,
        LlmProviderKind, LlmRequest, Meeting, MeetingDetail, MeetingStatus, PermissionReport,
        PermissionState, PrivacyPane, RecordingState, SearchHit, SecretId, SecretsStatus, Settings,
        SttBatchRequest, event,
    },
    llm, secrets,
    session::Session,
    storage::Store,
    stt,
};

const MAX_ENHANCED_TOKENS: u32 = 8_192;
const IMPORT_EXTENSIONS: [&str; 4] = ["mp3", "mp4", "m4a", "wav"];

pub struct AppState {
    pub store: Arc<Store>,
    pub audio_dir: PathBuf,
    pub session: Mutex<Option<Session>>,
}

impl AppState {
    fn recording_path(&self, meeting_id: &str) -> PathBuf {
        self.audio_dir.join(format!("{meeting_id}.m4a"))
    }

    async fn ensure_not_recording(&self, meeting_id: &str) -> AppResult<()> {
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

#[tauri::command(async)]
pub fn save_settings(state: State<'_, AppState>, settings: Settings) -> AppResult<Settings> {
    state.store.save_settings(&settings)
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
pub fn get_meeting(state: State<'_, AppState>, id: String) -> AppResult<MeetingDetail> {
    state.store.meeting(&id)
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

#[tauri::command(async)]
pub fn save_raw_notes(
    state: State<'_, AppState>,
    id: String,
    raw_notes: String,
    anchors: Vec<AnchorDraft>,
) -> AppResult<()> {
    state.store.save_raw_notes(&id, &raw_notes, &anchors)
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
    state: State<'_, AppState>,
    title: Option<String>,
) -> AppResult<Meeting> {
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
    let started = Session::start(
        &app,
        state.store.clone(),
        &meeting,
        state.recording_path(&meeting.id),
        settings.stt_model,
    );
    match started {
        Ok(running) => {
            let _ = app.emit(event::RECORDING_STATE, running.state());
            *session = Some(running);
            Ok(meeting)
        }
        Err(error) => {
            // Nothing was captured, so leave no empty meeting behind.
            let _ = state.store.delete_meeting(&meeting.id);
            Err(error)
        }
    }
}

#[tauri::command]
pub async fn stop_recording(app: AppHandle, state: State<'_, AppState>) -> AppResult<Meeting> {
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

    let stopped = running.stop(state.store.clone()).await;
    if stopped.is_err() {
        let _ = state.store.set_status(&meeting_id, MeetingStatus::Failed);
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
    let api_key = secrets::load(SecretId::Deepgram)?.ok_or_else(|| {
        AppError::MissingApiKey("Add a Deepgram API key in Settings to import audio.".into())
    })?;

    let settings = state.store.settings()?;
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
            let segments = stt::provider()?
                .transcribe_file(SttBatchRequest {
                    api_key,
                    model: settings.stt_model,
                    audio_path: dest.clone(),
                })
                .await?;
            store.insert_segments(&id, &segments)?;
            let duration_sec = u32::try_from(duration_ms / 1000).unwrap_or(0);
            store.finish_meeting(&id, duration_sec, Some(&dest))
        };
        match work.await {
            Ok(_) => progress(ImportStage::Done, None),
            Err(error) => {
                let _ = std::fs::remove_file(&dest);
                let _ = store.set_status(&id, MeetingStatus::Failed);
                progress(ImportStage::Failed, Some(error.to_string()));
            }
        }
    });
    Ok(meeting)
}

// ------------------------------------------------------------- enhancement

#[tauri::command]
pub async fn enhance_notes(state: State<'_, AppState>, id: String) -> AppResult<MeetingDetail> {
    state.ensure_not_recording(&id).await?;
    let settings = state.store.settings()?;
    if settings.llm_model.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "Choose a model for note enhancement in Settings.".into(),
        ));
    }
    let api_key = match settings.llm_provider {
        LlmProviderKind::Anthropic => {
            Some(secrets::load(SecretId::Anthropic)?.ok_or_else(|| {
                AppError::MissingApiKey("Add an Anthropic API key in Settings.".into())
            })?)
        }
        // Local OpenAI-compatible servers often need no key; hosted ones reject the call.
        LlmProviderKind::OpenaiCompatible => secrets::load(SecretId::OpenaiCompatible)?,
        LlmProviderKind::Ollama => None,
    };

    let detail = state.store.meeting(&id)?;
    let prompt = llm::build_prompt(&detail)?;
    let response = llm::provider(settings.llm_provider)?
        .complete(LlmRequest {
            api_key,
            base_url: settings.llm_base_url,
            model: settings.llm_model,
            system: prompt.system,
            user: prompt.user,
            max_output_tokens: MAX_ENHANCED_TOKENS,
        })
        .await?;
    let enhanced = llm::validate_response(&response, &detail)?;
    state.store.save_enhanced_notes(&id, &enhanced)?;
    // Only recordings finished under AfterEnhancement have audio_expires_at == None;
    // changing the setting later must never shorten the life of an older recording.
    if settings.audio_retention == AudioRetention::AfterEnhancement
        && detail.meeting.audio_path.is_some()
        && detail.meeting.audio_expires_at.is_none()
    {
        state.store.purge_audio(&id)?;
    }
    state.store.meeting(&id)
}
