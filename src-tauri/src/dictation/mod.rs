//! Opt-in local Voice Typing.
//!
//! Nothing here prompts for Accessibility from a status check. The user turns Voice Typing on
//! explicitly, and only then may macOS be asked for Accessibility. Voice Typing is strictly
//! local: it never opens Deepgram or any network transcription provider, and capture never
//! touches `SystemTapSource` or writes audio to disk.

pub mod accessibility;
pub mod paste;

#[cfg(test)]
mod tests;

use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{mpsc, oneshot};

use crate::{
    audio,
    commands::AppState,
    contracts::{
        AppError, AppResult, AppleSpeechAvailability, AudioFrame, FRAME_CHANNEL_CAPACITY,
        LocalSttEngine, PermissionState, STT_EVENT_CHANNEL_CAPACITY, SegmentDraft, Settings,
        SttEvent, SttHints, SttProvider, SttStreamRequest, Track, VoiceTypingEvent,
        VoiceTypingHealth, VoiceTypingHealthStatus, VoiceTypingHotkey, VoiceTypingMode,
        VoiceTypingState, event,
    },
    detect, stt,
};

use paste::DeliveryOutcome;

/// A burst is capped so memory stays bounded even when the shortcut is never released.
pub const MAX_DICTATION_DURATION: Duration = Duration::from_secs(60);

/// Microphone-only capture connected by Cycle 1 integration. Voice Typing never uses
/// `SystemTapSource` or writes audio to disk.
pub(crate) trait MicBurst: Send {
    fn stop(self: Box<Self>);
}

pub(crate) type MicStarter =
    Arc<dyn Fn(mpsc::Sender<AudioFrame>) -> AppResult<Box<dyn MicBurst>> + Send + Sync>;

/// Adapts the microphone-only [`audio::MicStream`] to Voice Typing's burst lifecycle.
pub(crate) struct MicStreamBurst(pub(crate) audio::MicStream);

impl MicBurst for MicStreamBurst {
    fn stop(self: Box<Self>) {
        if let Err(error) = self.0.stop() {
            eprintln!("dictation: could not stop microphone capture: {error}");
        }
    }
}

struct DictationInner {
    state: VoiceTypingState,
    starting: bool,
    /// A Hold release arrived while the microphone burst was still starting, so the burst
    /// must stop as soon as it reaches `Listening`.
    stop_while_starting: bool,
    stop_tx: Option<oneshot::Sender<()>>,
    starter: Option<MicStarter>,
}

impl Default for DictationInner {
    fn default() -> Self {
        Self {
            state: VoiceTypingState::Disabled,
            starting: false,
            stop_while_starting: false,
            stop_tx: None,
            starter: None,
        }
    }
}

impl DictationInner {
    /// Enters `Listening` with `stop_tx`. When a Hold release arrived during startup, the saved
    /// stop signal fires immediately so the burst stops instead of waiting for its 60 s cap.
    fn enter_listening(&mut self, stop_tx: oneshot::Sender<()>) -> bool {
        self.starting = false;
        self.state = VoiceTypingState::Listening;
        self.stop_tx = Some(stop_tx);
        if self.stop_while_starting {
            self.stop_while_starting = false;
            if let Some(tx) = self.stop_tx.take() {
                let _ = tx.send(());
            }
            true
        } else {
            false
        }
    }
}

/// Managed state for the Voice Typing controller.
#[derive(Default)]
pub struct Dictation {
    inner: Mutex<DictationInner>,
}

impl Dictation {
    fn lock(&self) -> MutexGuard<'_, DictationInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn current_state(&self) -> VoiceTypingState {
        self.lock().state
    }

    /// Connects the microphone-only capture factory. Called once from integration setup.
    pub(crate) fn set_mic_starter(&self, starter: MicStarter) {
        self.lock().starter = Some(starter);
    }

    /// Stops any active listening burst on app exit.
    pub fn shutdown(&self) {
        let mut inner = self.lock();
        if let Some(tx) = inner.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

/// Which local engine Voice Typing uses. Always `Whisper` or `AppleSpeech`, never cloud.
pub fn effective_engine(settings: &Settings) -> LocalSttEngine {
    settings
        .voice_typing_engine
        .unwrap_or(settings.local_stt_engine)
}

/// The Voice Typing shortcut to register for these settings. Nothing registers unless the user
/// enabled Voice Typing and chose a key.
pub fn registered_hotkey(settings: &Settings) -> Option<VoiceTypingHotkey> {
    settings
        .voice_typing_enabled
        .then_some(settings.voice_typing_hotkey)
        .flatten()
}

/// Pure health computation with an injectable trust probe. The disabled path never calls the
/// probe, so a status check cannot prompt for Accessibility.
pub(crate) fn health_with_trust(
    settings: &Settings,
    is_trusted: impl FnOnce() -> bool,
) -> VoiceTypingHealth {
    let engine = effective_engine(settings);
    if !settings.voice_typing_enabled {
        return VoiceTypingHealth {
            enabled: false,
            accessibility_granted: false,
            status: VoiceTypingHealthStatus::Disabled,
            engine,
            hotkey: settings.voice_typing_hotkey,
            mode: settings.voice_typing_mode,
        };
    }
    let accessibility_granted = is_trusted();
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

/// Status for Settings and the health report. Never prompts for Accessibility.
pub fn health(settings: &Settings) -> VoiceTypingHealth {
    health_with_trust(settings, accessibility::is_trusted_no_prompt)
}

/// Whether this process already has Accessibility access, without prompting.
pub fn check_accessibility_no_prompt() -> bool {
    accessibility::is_trusted_no_prompt()
}

/// Opens the strictly local speech-to-text provider for Voice Typing. Never opens Deepgram or
/// any network provider, even when Settings are in Cloud Fast mode.
pub(crate) fn open_local_provider(
    settings: &Settings,
    state: &AppState,
) -> AppResult<Box<dyn SttProvider>> {
    match effective_engine(settings) {
        LocalSttEngine::Whisper => {
            let path = state
                .models
                .installed_path(settings.whisper_model)
                .ok_or_else(|| {
                    AppError::ModelMissing(
                        "Download a Whisper model in Settings to use Voice Typing on this Mac."
                            .into(),
                    )
                })?;
            Ok(stt::local_provider(Arc::clone(&state.whisper), path))
        }
        LocalSttEngine::AppleSpeech => {
            let status = stt::apple_speech::status(settings.stt_language.as_deref());
            match status.availability {
                AppleSpeechAvailability::Ready => Ok(stt::apple_speech_provider()),
                AppleSpeechAvailability::AssetRequired => {
                    Err(AppError::ModelMissing(status.message))
                }
                AppleSpeechAvailability::RequiresMacos26 | AppleSpeechAvailability::Unavailable => {
                    Err(AppError::LocalModel(status.message))
                }
            }
        }
    }
}

/// Streams one microphone burst through `provider` and joins final segments in `start_ms` order.
pub(crate) async fn transcribe_burst(
    provider: Box<dyn SttProvider>,
    frames: mpsc::Receiver<AudioFrame>,
    hints: SttHints,
) -> AppResult<String> {
    let request = SttStreamRequest {
        api_key: None,
        model: String::new(),
        track: Track::Me,
        diarize: false,
        hints,
    };
    let (events_tx, mut events_rx) = mpsc::channel::<SttEvent>(STT_EVENT_CHANNEL_CAPACITY);
    let mut stream = provider.stream(request, frames, events_tx);
    let mut finals: Vec<SegmentDraft> = Vec::new();
    let mut events_closed = false;
    let mut stream_result = None;

    while stream_result.is_none() {
        tokio::select! {
            result = stream.as_mut() => {
                stream_result = Some(result);
            }
            event = events_rx.recv(), if !events_closed => {
                match event {
                    Some(SttEvent::Segment(segment)) if segment.is_final => finals.push(segment),
                    Some(_) => {}
                    None => events_closed = true,
                }
            }
        }
    }
    // Dropping the completed stream guarantees its event sender is gone before draining.
    drop(stream);
    while let Some(event) = events_rx.recv().await {
        if let SttEvent::Segment(segment) = event
            && segment.is_final
        {
            finals.push(segment);
        }
    }
    stream_result.expect("stream result set by loop")?;

    finals.sort_by_key(|segment| segment.start_ms);
    let text = finals
        .into_iter()
        .map(|segment| segment.text.trim().to_owned())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    Ok(text)
}

fn emit_status(app: &AppHandle, payload: VoiceTypingEvent) {
    let _ = app.emit(event::VOICE_TYPING_STATUS, payload);
}

fn update_state(app: &AppHandle, next: VoiceTypingState) {
    if let Some(dictation) = app.try_state::<Dictation>() {
        dictation.lock().state = next;
    }
    crate::tray::refresh(app);
}

async fn start_dictation(app: &AppHandle) -> AppResult<()> {
    let state = app.state::<AppState>();
    let settings = state.store.settings()?;
    if !settings.voice_typing_enabled {
        return Err(AppError::InvalidInput(
            "Turn on Voice Typing in Settings first.".into(),
        ));
    }

    let session = state.session.lock().await;
    if session.is_some() {
        return Err(AppError::Busy(
            "Stop the recording before using Voice Typing.".into(),
        ));
    }

    let dictation = app.state::<Dictation>();
    {
        let mut inner = dictation.lock();
        if inner.starting
            || matches!(
                inner.state,
                VoiceTypingState::Listening | VoiceTypingState::Transcribing
            )
        {
            return Err(AppError::Busy("Voice Typing is already running.".into()));
        }
        inner.starting = true;
        inner.stop_while_starting = false;
    }

    let outcome = start_reserved(app, &state, &dictation, settings).await;
    if outcome.is_err() {
        let mut inner = dictation.lock();
        inner.starting = false;
        inner.stop_while_starting = false;
        inner.state = VoiceTypingState::Idle;
        inner.stop_tx = None;
        crate::tray::refresh(app);
    }
    drop(session);
    outcome
}

async fn start_reserved(
    app: &AppHandle,
    state: &AppState,
    dictation: &Dictation,
    settings: Settings,
) -> AppResult<()> {
    let hints = state.store.stt_hints(&settings)?;
    let starter = dictation.lock().starter.clone().ok_or_else(|| {
        AppError::Audio("Voice Typing microphone capture is not available yet.".into())
    })?;

    let blocking_app = app.clone();
    let blocking_settings = settings.clone();
    let provider = crate::commands::blocking(move || {
        let permission = audio::permissions();
        if permission.microphone != PermissionState::Granted {
            return Err(AppError::MicrophoneDenied(
                "Allow microphone access in System Settings, then start again.".into(),
            ));
        }
        let app_state = blocking_app.state::<AppState>();
        open_local_provider(&blocking_settings, &app_state)
    })
    .await?;

    let (frames_tx, frames_rx) = mpsc::channel::<AudioFrame>(FRAME_CHANNEL_CAPACITY);
    let mic = starter(frames_tx)?;
    detect::recording_started(app);

    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    {
        let mut inner = dictation.lock();
        inner.enter_listening(stop_tx);
    }
    crate::tray::refresh(app);
    emit_status(
        app,
        VoiceTypingEvent {
            state: VoiceTypingState::Listening,
            pasted: None,
            clipboard_fallback: false,
            message: None,
        },
    );

    let task_app = app.clone();
    tauri::async_runtime::spawn(async move {
        run_burst(task_app, mic, provider, frames_rx, stop_rx, hints).await;
    });
    Ok(())
}

async fn run_burst(
    app: AppHandle,
    mic: Box<dyn MicBurst>,
    provider: Box<dyn SttProvider>,
    frames: mpsc::Receiver<AudioFrame>,
    stop_rx: oneshot::Receiver<()>,
    hints: SttHints,
) {
    tokio::select! {
        _ = stop_rx => {}
        _ = tokio::time::sleep(MAX_DICTATION_DURATION) => {}
    }

    if tauri::async_runtime::spawn_blocking(move || mic.stop())
        .await
        .is_err()
    {
        eprintln!("dictation: microphone capture stop task stopped unexpectedly.");
    }
    detect::recording_stopped(&app);

    if let Some(dictation) = app.try_state::<Dictation>() {
        let mut inner = dictation.lock();
        inner.state = VoiceTypingState::Transcribing;
        inner.stop_tx = None;
    }
    crate::tray::refresh(&app);
    emit_status(
        &app,
        VoiceTypingEvent {
            state: VoiceTypingState::Transcribing,
            pasted: None,
            clipboard_fallback: false,
            message: None,
        },
    );

    let event = match transcribe_burst(provider, frames, hints).await {
        Ok(text) => {
            let trusted = accessibility::is_trusted_no_prompt();
            match paste::deliver_text(&app, &text, trusted).await {
                Ok(DeliveryOutcome::Empty) => VoiceTypingEvent {
                    state: VoiceTypingState::Idle,
                    pasted: None,
                    clipboard_fallback: false,
                    message: None,
                },
                Ok(DeliveryOutcome::Pasted { .. }) => VoiceTypingEvent {
                    state: VoiceTypingState::Idle,
                    pasted: Some(true),
                    clipboard_fallback: false,
                    message: None,
                },
                Ok(DeliveryOutcome::ClipboardFallback) => VoiceTypingEvent {
                    state: VoiceTypingState::Idle,
                    pasted: Some(false),
                    clipboard_fallback: true,
                    message: Some("Dictation copied — press Cmd+V".to_owned()),
                },
                Err(error) => {
                    eprintln!("dictation: delivery failed: {error}");
                    VoiceTypingEvent {
                        state: VoiceTypingState::Idle,
                        pasted: None,
                        clipboard_fallback: false,
                        message: Some("Could not deliver the dictation.".to_owned()),
                    }
                }
            }
        }
        Err(error) => {
            eprintln!("dictation: transcription failed: {error}");
            VoiceTypingEvent {
                state: VoiceTypingState::Idle,
                pasted: None,
                clipboard_fallback: false,
                message: Some("Could not finish transcribing the dictation.".to_owned()),
            }
        }
    };

    update_state(&app, event.state);
    emit_status(&app, event);
}

fn request_stop(app: &AppHandle) -> AppResult<()> {
    let Some(dictation) = app.try_state::<Dictation>() else {
        return Ok(());
    };
    let mut inner = dictation.lock();
    if inner.state == VoiceTypingState::Listening
        && let Some(tx) = inner.stop_tx.take()
    {
        let _ = tx.send(());
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeyAction {
    None,
    Start,
    Stop,
}

/// Pure hotkey mapping: Toggle starts/stops on press, Hold starts on press and stops on release.
fn hotkey_action(
    mode: VoiceTypingMode,
    pressed: bool,
    state: VoiceTypingState,
    starting: bool,
) -> HotkeyAction {
    match mode {
        VoiceTypingMode::Toggle => {
            if !pressed {
                return HotkeyAction::None;
            }
            match state {
                VoiceTypingState::Listening => HotkeyAction::Stop,
                VoiceTypingState::Transcribing => HotkeyAction::None,
                _ if starting => HotkeyAction::None,
                _ => HotkeyAction::Start,
            }
        }
        VoiceTypingMode::Hold => {
            if pressed {
                if starting
                    || matches!(
                        state,
                        VoiceTypingState::Listening | VoiceTypingState::Transcribing
                    )
                {
                    HotkeyAction::None
                } else {
                    HotkeyAction::Start
                }
            } else if state == VoiceTypingState::Listening {
                HotkeyAction::Stop
            } else {
                HotkeyAction::None
            }
        }
    }
}

/// A Hold release that arrives while the mic burst is still starting cannot wait for
/// `Listening`: remember it so `start_reserved` stops the burst immediately on transition.
fn hold_release_while_starting(
    mode: VoiceTypingMode,
    pressed: bool,
    inner: &mut DictationInner,
) -> bool {
    if mode == VoiceTypingMode::Hold && !pressed && inner.starting {
        inner.stop_while_starting = true;
        true
    } else {
        false
    }
}

/// Entry point for the global Voice Typing shortcut. Ignored entirely while Voice Typing is off.
pub fn handle_hotkey(app: &AppHandle, pressed: bool) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let settings = match state.store.settings() {
        Ok(settings) => settings,
        Err(_) => return,
    };
    if !settings.voice_typing_enabled {
        return;
    }
    let Some(dictation) = app.try_state::<Dictation>() else {
        return;
    };
    let action = {
        let mut inner = dictation.lock();
        if hold_release_while_starting(settings.voice_typing_mode, pressed, &mut inner) {
            return;
        }
        hotkey_action(
            settings.voice_typing_mode,
            pressed,
            inner.state,
            inner.starting,
        )
    };
    match action {
        HotkeyAction::None => {}
        HotkeyAction::Start => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = start_dictation(&app).await {
                    eprintln!("dictation: could not start: {error}");
                }
            });
        }
        HotkeyAction::Stop => {
            if let Err(error) = request_stop(app) {
                eprintln!("dictation: could not stop: {error}");
            }
        }
    }
}

#[tauri::command]
pub async fn voice_typing_status(state: State<'_, AppState>) -> AppResult<VoiceTypingHealth> {
    let settings = state.store.settings()?;
    Ok(health(&settings))
}

#[tauri::command]
pub async fn request_accessibility_permission() -> AppResult<bool> {
    crate::commands::blocking(|| Ok(accessibility::request_trust_prompt())).await
}

#[tauri::command]
pub async fn start_voice_typing(app: AppHandle, _state: State<'_, AppState>) -> AppResult<()> {
    start_dictation(&app).await
}

#[tauri::command]
pub async fn stop_voice_typing(app: AppHandle, _state: State<'_, AppState>) -> AppResult<()> {
    request_stop(&app)
}
