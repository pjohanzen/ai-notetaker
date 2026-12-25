//! The live recording session: capture, one transcription task per track, and storage.

use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use tauri::{AppHandle, Emitter, async_runtime::JoinHandle};
use tokio::sync::mpsc;

use crate::{
    audio::Capture,
    commands::AppState,
    contracts::{
        ApiKey, AppError, AppResult, CaptureConfig, CaptureMode, CaptureOutputs,
        FRAME_CHANNEL_CAPACITY, LocalSttEngine, Meeting, PrivacyMode, RecordingState,
        STT_EVENT_CHANNEL_CAPACITY, SecretId, Settings, SttConnection, SttEvent, SttHints,
        SttProvider, SttStatusEvent, SttStreamRequest, Track, TranscriptSegment, event,
    },
    copilot::{self, LiveCopilot},
    helper::ModelHelper,
    importer::OpenedStt,
    secrets,
    storage::Store,
    stt,
};

/// How long stopping waits for the last words before giving up on them.
const CLOUD_FLUSH_TIMEOUT: Duration = Duration::from_secs(12);
/// Local transcription may still have a queue to work through.
const LOCAL_FLUSH_TIMEOUT: Duration = Duration::from_secs(90);

/// Which transcription a recording or import uses, fixed when it starts.
#[derive(Clone)]
pub enum SttEngine {
    Cloud {
        model: String,
    },
    Local {
        helper: Arc<ModelHelper>,
        /// `None` when the chosen model is not downloaded. Never falls back to the cloud.
        model_path: Option<PathBuf>,
    },
    /// Apple Speech in Local-Only mode. Never falls back to the cloud.
    AppleSpeech {
        language: Option<String>,
    },
}

impl SttEngine {
    pub fn from_settings(settings: &Settings, state: &AppState) -> Self {
        match settings.privacy_mode {
            PrivacyMode::CloudFast => Self::Cloud {
                model: settings.stt_model.clone(),
            },
            PrivacyMode::LocalOnly => match settings.local_stt_engine {
                LocalSttEngine::Whisper => Self::Local {
                    helper: Arc::clone(&state.whisper),
                    model_path: state.models.installed_path(settings.whisper_model),
                },
                LocalSttEngine::AppleSpeech => Self::AppleSpeech {
                    language: settings.stt_language.clone(),
                },
            },
        }
    }

    /// The provider with its key and model name, or what the user has to set up first.
    pub fn open(&self) -> AppResult<(Box<dyn SttProvider>, Option<ApiKey>, String)> {
        match self {
            Self::Cloud { model } => {
                let key = secrets::load(SecretId::Deepgram)?.ok_or_else(|| {
                    AppError::MissingApiKey(
                        "Add a Deepgram API key in Settings to transcribe.".into(),
                    )
                })?;
                let provider = stt::cloud_provider(PrivacyMode::CloudFast)?;
                Ok((provider, Some(key), model.clone()))
            }
            Self::Local { helper, model_path } => {
                let path = model_path.clone().ok_or_else(|| {
                    AppError::ModelMissing(
                        "Download a transcription model in Settings to transcribe on this Mac."
                            .into(),
                    )
                })?;
                let provider = stt::local_provider(Arc::clone(helper), path);
                Ok((provider, None, String::new()))
            }
            Self::AppleSpeech { language } => {
                let status = stt::apple_speech_status_blocking(language.as_deref());
                match status.availability {
                    crate::contracts::AppleSpeechAvailability::Ready => {
                        Ok((stt::apple_speech_provider(), None, String::new()))
                    }
                    crate::contracts::AppleSpeechAvailability::AssetRequired => {
                        Err(AppError::ModelMissing(status.message))
                    }
                    crate::contracts::AppleSpeechAvailability::RequiresMacos26
                    | crate::contracts::AppleSpeechAvailability::Unavailable => {
                        Err(AppError::LocalModel(status.message))
                    }
                }
            }
        }
    }

    /// As `open`, for a file.
    pub fn open_with(&self, hints: SttHints) -> AppResult<OpenedStt> {
        let (provider, api_key, model) = self.open()?;
        Ok(OpenedStt {
            provider,
            api_key,
            model,
            hints,
        })
    }

    fn flush_timeout(&self) -> Duration {
        match self {
            Self::Cloud { .. } => CLOUD_FLUSH_TIMEOUT,
            Self::Local { .. } | Self::AppleSpeech { .. } => LOCAL_FLUSH_TIMEOUT,
        }
    }
}

pub struct Session {
    pub meeting_id: String,
    capture: Capture,
    collector: JoinHandle<()>,
    flush_timeout: Duration,
    copilot: Option<LiveCopilot>,
}

impl Session {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        app: &AppHandle,
        store: Arc<Store>,
        meeting: &Meeting,
        recording_path: PathBuf,
        engine: SttEngine,
        hints: SttHints,
        echo_suppression: Arc<AtomicBool>,
        mode: CaptureMode,
    ) -> AppResult<Self> {
        let (mic_tx, mic_rx) = mpsc::channel(FRAME_CHANNEL_CAPACITY);
        let (system_tx, system_rx) = mpsc::channel(FRAME_CHANNEL_CAPACITY);
        let (events_tx, events_rx) = mpsc::channel(STT_EVENT_CHANNEL_CAPACITY);

        let level_app = app.clone();
        let warning_app = app.clone();
        let capture = Capture::start(
            CaptureConfig {
                recording_path,
                echo_suppression,
                mode,
            },
            CaptureOutputs {
                mic_frames: mic_tx,
                system_frames: system_tx,
                on_level: Box::new(move |level| {
                    let _ = level_app.emit(event::AUDIO_LEVEL, level);
                }),
                on_warning: Box::new(move |warning| {
                    let _ = warning_app.emit(event::CAPTURE_WARNING, warning);
                }),
            },
        )?;

        let tracks = match mode {
            CaptureMode::Meeting => vec![(Track::Me, mic_rx), (Track::Others, system_rx)],
            CaptureMode::MicOnly => {
                drop(system_rx);
                vec![(Track::Me, mic_rx)]
            }
        };
        for (track, frames) in tracks {
            let events = events_tx.clone();
            let engine = engine.clone();
            let hints = hints.clone();
            tauri::async_runtime::spawn(async move {
                let ran = transcribe_track(track, engine, hints, frames, events.clone()).await;
                if let Err(error) = ran {
                    let _ = events
                        .send(SttEvent::Status(SttStatusEvent {
                            track,
                            connection: SttConnection::Failed,
                            message: Some(error.to_string()),
                        }))
                        .await;
                }
            });
        }
        drop(events_tx);

        // The recording never depends on the co-pilot.
        let copilot = copilot::start(app, Arc::clone(&store), &meeting.id)
            .inspect_err(|error| eprintln!("copilot: not running for this recording: {error}"))
            .ok();
        let collector = tauri::async_runtime::spawn(collect(
            app.clone(),
            store,
            meeting.id.clone(),
            events_rx,
            copilot.clone(),
        ));

        Ok(Self {
            meeting_id: meeting.id.clone(),
            capture,
            collector,
            flush_timeout: engine.flush_timeout(),
            copilot,
        })
    }

    pub fn state(&self) -> RecordingState {
        RecordingState {
            meeting_id: Some(self.meeting_id.clone()),
            elapsed_ms: self.capture.elapsed_ms(),
        }
    }

    /// Finalizes the recording, waits for the last transcript segments, and marks the
    /// meeting ready. The meeting has its recording before the wait, so nothing is lost when the
    /// app is ended during it. `at_most` shortens the wait.
    pub async fn stop(self, store: Arc<Store>, at_most: Option<Duration>) -> AppResult<Meeting> {
        let Self {
            meeting_id,
            capture,
            mut collector,
            flush_timeout,
            copilot,
        } = self;
        let summary = tauri::async_runtime::spawn_blocking(move || capture.stop())
            .await
            .map_err(|error| AppError::Audio(error.to_string()))??;
        let duration_sec = u32::try_from(summary.duration_ms / 1000).unwrap_or(0);
        if let Err(error) = store.attach_audio(&meeting_id, duration_sec, &summary.recording_path) {
            eprintln!("recording: could not note where the audio is yet: {error}");
        }

        let wait = at_most.map_or(flush_timeout, |limit| limit.min(flush_timeout));
        if tokio::time::timeout(wait, &mut collector).await.is_err() {
            collector.abort();
        }
        if let Some(copilot) = copilot {
            copilot.stop();
        }
        store.finish_meeting(&meeting_id, duration_sec, Some(&summary.recording_path))
    }
}

/// Without a key or a model the recording carries on; the UI is told transcription is off.
async fn transcribe_track(
    track: Track,
    engine: SttEngine,
    hints: SttHints,
    frames: mpsc::Receiver<crate::contracts::AudioFrame>,
    events: mpsc::Sender<SttEvent>,
) -> AppResult<()> {
    let (provider, api_key, model) = engine.open()?;
    let request = SttStreamRequest {
        api_key,
        model,
        track,
        diarize: track == Track::Others,
        hints,
    };
    provider.stream(request, frames, events).await
}

/// Stores final segments and forwards everything to the UI and the co-pilot.
async fn collect(
    app: AppHandle,
    store: Arc<Store>,
    meeting_id: String,
    mut events: mpsc::Receiver<SttEvent>,
    copilot: Option<LiveCopilot>,
) {
    while let Some(message) = events.recv().await {
        match message {
            SttEvent::Status(status) => {
                let _ = app.emit(event::STT_STATUS, status);
            }
            SttEvent::Segment(draft) if draft.is_final => {
                match store.insert_segments(&meeting_id, std::slice::from_ref(&draft)) {
                    Ok(stored) => {
                        for segment in stored {
                            if let Some(copilot) = &copilot {
                                copilot.observe(&segment);
                            }
                            let _ = app.emit(event::TRANSCRIPT_SEGMENT, segment);
                        }
                    }
                    Err(error) => {
                        let _ = app.emit(
                            event::STT_STATUS,
                            SttStatusEvent {
                                track: draft.track,
                                connection: SttConnection::Failed,
                                message: Some(format!("Could not save the transcript: {error}")),
                            },
                        );
                    }
                }
            }
            SttEvent::Segment(draft) => {
                let id = match draft.track {
                    Track::Me => "interim-me",
                    Track::Others => "interim-others",
                };
                let _ = app.emit(
                    event::TRANSCRIPT_SEGMENT,
                    TranscriptSegment {
                        id: id.into(),
                        meeting_id: meeting_id.clone(),
                        track: draft.track,
                        speaker_label: draft.speaker_label,
                        start_ms: draft.start_ms,
                        end_ms: draft.end_ms,
                        text: draft.text,
                        is_final: false,
                    },
                );
            }
        }
    }
}
