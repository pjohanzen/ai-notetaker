//! The live recording session: capture, one transcription task per track, and storage.

use std::{path::PathBuf, sync::Arc, time::Duration};

use tauri::{AppHandle, Emitter, async_runtime::JoinHandle};
use tokio::sync::mpsc;

use crate::{
    audio::Capture,
    contracts::{
        AppError, AppResult, CaptureConfig, CaptureOutputs, FRAME_CHANNEL_CAPACITY, Meeting,
        RecordingState, STT_EVENT_CHANNEL_CAPACITY, SttConnection, SttEvent, SttStatusEvent,
        SttStreamRequest, Track, TranscriptSegment, event,
    },
    secrets,
    storage::Store,
    stt,
};

/// How long stopping waits for the last words before giving up on them.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(12);

pub struct Session {
    pub meeting_id: String,
    capture: Capture,
    collector: JoinHandle<()>,
}

impl Session {
    pub fn start(
        app: &AppHandle,
        store: Arc<Store>,
        meeting: &Meeting,
        recording_path: PathBuf,
        stt_model: String,
    ) -> AppResult<Self> {
        let (mic_tx, mic_rx) = mpsc::channel(FRAME_CHANNEL_CAPACITY);
        let (system_tx, system_rx) = mpsc::channel(FRAME_CHANNEL_CAPACITY);
        let (events_tx, events_rx) = mpsc::channel(STT_EVENT_CHANNEL_CAPACITY);

        let level_app = app.clone();
        let warning_app = app.clone();
        let capture = Capture::start(
            CaptureConfig { recording_path },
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

        for (track, frames) in [(Track::Me, mic_rx), (Track::Others, system_rx)] {
            let events = events_tx.clone();
            let model = stt_model.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = transcribe_track(track, model, frames, events.clone()).await {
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

        let collector =
            tauri::async_runtime::spawn(collect(app.clone(), store, meeting.id.clone(), events_rx));

        Ok(Self {
            meeting_id: meeting.id.clone(),
            capture,
            collector,
        })
    }

    pub fn state(&self) -> RecordingState {
        RecordingState {
            meeting_id: Some(self.meeting_id.clone()),
            elapsed_ms: self.capture.elapsed_ms(),
        }
    }

    /// Finalizes the recording, waits for the last transcript segments, and marks the
    /// meeting ready.
    pub async fn stop(self, store: Arc<Store>) -> AppResult<Meeting> {
        let Self {
            meeting_id,
            capture,
            mut collector,
        } = self;
        let summary = tauri::async_runtime::spawn_blocking(move || capture.stop())
            .await
            .map_err(|error| AppError::Audio(error.to_string()))??;

        if tokio::time::timeout(FLUSH_TIMEOUT, &mut collector)
            .await
            .is_err()
        {
            collector.abort();
        }

        let duration_sec = u32::try_from(summary.duration_ms / 1000).unwrap_or(0);
        store.finish_meeting(&meeting_id, duration_sec, Some(&summary.recording_path))
    }
}

/// Without a key the recording carries on; the UI is told transcription is off.
async fn transcribe_track(
    track: Track,
    model: String,
    frames: mpsc::Receiver<crate::contracts::AudioFrame>,
    events: mpsc::Sender<SttEvent>,
) -> AppResult<()> {
    let api_key = secrets::load(crate::contracts::SecretId::Deepgram)?.ok_or_else(|| {
        AppError::MissingApiKey("Add a Deepgram API key in Settings to transcribe.".into())
    })?;
    let request = SttStreamRequest {
        api_key,
        model,
        track,
        diarize: track == Track::Others,
    };
    stt::provider()?.stream(request, frames, events).await
}

/// Stores final segments and forwards everything to the UI.
async fn collect(
    app: AppHandle,
    store: Arc<Store>,
    meeting_id: String,
    mut events: mpsc::Receiver<SttEvent>,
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
