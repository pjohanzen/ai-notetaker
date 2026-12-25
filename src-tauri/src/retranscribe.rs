//! Transcribing a meeting's stored audio again. Owned by `audio-glossary-retranscribe`.

use std::{path::Path, sync::Arc};

use chrono::{DateTime, Utc};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::Mutex;

use crate::{
    commands::AppState,
    contracts::{
        AppError, AppResult, AppleSpeechAvailability, BoxFuture, ImportProgress, ImportStage,
        MeetingDetail, ModelId, PrivacyMode, RetranscribeEngine, RetranscribeOptions, SecretId,
        SttBatchRequest, SttHints, event,
    },
    helper::ModelHelper,
    importer::OpenedStt,
    insights, privacy, secrets,
    storage::Store,
    stt::{self, models::ModelStore},
};

/// Returns the meeting id currently being recorded, if any.
type RecordingProbe<'a> = &'a (dyn Fn() -> BoxFuture<'a, Option<String>> + Send + Sync);

/// Opens an STT provider for the already-validated engine and hints.
type OpenProvider<'a> = &'a (dyn Fn(&RetranscribeEngine, SttHints) -> AppResult<OpenedStt> + Sync);

/// Emits an `import-progress` stage update.
type OnProgress<'a> = &'a (dyn Fn(ImportStage, Option<String>) + Send + Sync);

struct RetranscribeDeps<'a> {
    store: &'a Store,
    insights: &'a Mutex<()>,
    retranscribing: &'a Mutex<Option<String>>,
    current_recording: RecordingProbe<'a>,
    open_provider: OpenProvider<'a>,
    on_progress: OnProgress<'a>,
}

/// Ensures `state.retranscribing` is always cleared, including on early error, cancellation,
/// or unwind.
struct RetranscribeGuard<'a> {
    slot: &'a Mutex<Option<String>>,
    meeting_id: String,
    active: bool,
}

impl<'a> RetranscribeGuard<'a> {
    async fn acquire(slot: &'a Mutex<Option<String>>, meeting_id: &str) -> AppResult<Self> {
        let mut guard = slot.lock().await;
        if guard.is_some() {
            return Err(AppError::Busy(
                "Another meeting is already being transcribed again. Try once that is done.".into(),
            ));
        }
        *guard = Some(meeting_id.to_owned());
        Ok(Self {
            slot,
            meeting_id: meeting_id.to_owned(),
            active: true,
        })
    }

    async fn release(mut self) {
        self.active = false;
        let mut guard = self.slot.lock().await;
        if guard.as_deref() == Some(self.meeting_id.as_str()) {
            *guard = None;
        }
    }
}

impl Drop for RetranscribeGuard<'_> {
    fn drop(&mut self) {
        if self.active
            && let Ok(mut guard) = self.slot.try_lock()
            && guard.as_deref() == Some(self.meeting_id.as_str())
        {
            *guard = None;
        }
    }
}

/// Resolves with the meeting once its new transcript is in place; `import-progress` events report
/// the stages. Nothing changes until the new transcript is complete, and nothing at all when it
/// fails. `PrivacyLocked` for a Local-Only meeting with a cloud engine, with no override.
#[tauri::command]
pub async fn retranscribe_meeting(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    options: RetranscribeOptions,
) -> AppResult<MeetingDetail> {
    let session = &state.session;
    let current_recording = || -> BoxFuture<'_, Option<String>> {
        Box::pin(async move {
            session
                .lock()
                .await
                .as_ref()
                .map(|running| running.meeting_id.clone())
        })
    };

    let models = Arc::clone(&state.models);
    let whisper = Arc::clone(&state.whisper);
    let open_provider = |engine: &RetranscribeEngine, hints: SttHints| -> AppResult<OpenedStt> {
        open_engine(engine, &models, &whisper, hints)
    };

    let progress_app = app.clone();
    let progress_id = id.clone();
    let on_progress = |stage: ImportStage, message: Option<String>| {
        let _ = progress_app.emit(
            event::IMPORT_PROGRESS,
            ImportProgress {
                meeting_id: progress_id.clone(),
                stage,
                message,
            },
        );
    };

    let deps = RetranscribeDeps {
        store: &state.store,
        insights: &state.insights,
        retranscribing: &state.retranscribing,
        current_recording: &current_recording,
        open_provider: &open_provider,
        on_progress: &on_progress,
    };

    let detail = run_retranscribe(&deps, &id, &options).await?;
    insights::process_meeting(&app, id);
    Ok(detail)
}

async fn run_retranscribe(
    deps: &RetranscribeDeps<'_>,
    id: &str,
    options: &RetranscribeOptions,
) -> AppResult<MeetingDetail> {
    // 1. Meeting exists.
    let detail = deps.store.meeting(id)?;

    // 2. Ensure this meeting is not currently recording.
    if (deps.current_recording)().await.as_deref() == Some(id) {
        return Err(AppError::Busy(
            "Stop the recording before doing that.".into(),
        ));
    }

    // 3. Audio path is set, not expired, and the file exists.
    let audio_path_str = detail.meeting.audio_path.as_deref().ok_or_else(|| {
        AppError::NotFound("This meeting has no audio recording to transcribe again.".into())
    })?;
    if let Some(expires_at) = detail.meeting.audio_expires_at.as_deref()
        && is_audio_expired(expires_at)
    {
        return Err(AppError::NotFound(
            "This meeting's audio recording has expired and can no longer be transcribed.".into(),
        ));
    }
    let audio_path = Path::new(audio_path_str).to_path_buf();
    if !std::fs::metadata(&audio_path).is_ok_and(|meta| meta.is_file()) {
        return Err(AppError::NotFound(
            "This meeting's audio file is missing and cannot be transcribed again.".into(),
        ));
    }

    // 4. Privacy check BEFORE reading any key or building any provider.
    let settings = deps.store.settings()?;
    privacy::check_retranscribe(
        settings.privacy_mode,
        detail.meeting.local_only,
        &options.engine,
    )?;

    // 5. Language and engine validation.
    let language = stt::check_language(options.language.as_deref())?.map(str::to_owned);
    validate_engine(&options.engine)?;

    // 6. No other retranscription running; guard clears on return, error, or panic/drop.
    let guard = RetranscribeGuard::acquire(deps.retranscribing, id).await?;

    let result = async {
        // 7. For a local engine, nothing may be recording at all because Whisper is shared.
        if matches!(options.engine, RetranscribeEngine::Local { .. })
            && (deps.current_recording)().await.is_some()
        {
            return Err(AppError::Busy(
                "Stop the recording before transcribing again with a local model.".into(),
            ));
        }

        let mut hints = deps.store.stt_hints(&settings)?;
        hints.language = language;
        let opened = (deps.open_provider)(&options.engine, hints)?;

        (deps.on_progress)(ImportStage::Transcribing, None);
        let run_result = async {
            let segments = opened
                .provider
                .transcribe_file(SttBatchRequest {
                    api_key: opened.api_key,
                    model: opened.model,
                    audio_path,
                    hints: opened.hints,
                    layout: detail.meeting.audio_layout,
                    echo_suppression: settings.echo_suppression,
                })
                .await?;

            if !segments.iter().any(|seg| !seg.text.trim().is_empty()) {
                return Err(AppError::Transcription(
                    "No speech was recognized in this recording. Your existing transcript was kept."
                        .into(),
                ));
            }

            {
                let _running = deps.insights.lock().await;
                deps.store.replace_transcript(id, &segments)?;
                if let Err(error) = deps.store.sync_people(id) {
                    eprintln!("retranscribe: could not update speaker list in note file: {error}");
                }
            }
            deps.store.meeting(id)
        }
        .await;

        match &run_result {
            Ok(_) => (deps.on_progress)(ImportStage::Done, None),
            Err(error) => (deps.on_progress)(ImportStage::Failed, Some(error.to_string())),
        }
        run_result
    }
    .await;

    guard.release().await;
    result
}

fn validate_engine(engine: &RetranscribeEngine) -> AppResult<()> {
    match engine {
        RetranscribeEngine::Local {
            model: ModelId::VoiceEmbedding,
        } => Err(AppError::InvalidInput(
            "The voice model cannot transcribe. Choose a transcription model.".into(),
        )),
        RetranscribeEngine::Local { .. } | RetranscribeEngine::AppleSpeech => Ok(()),
        RetranscribeEngine::Cloud { model } => validate_cloud_model(model),
    }
}

fn validate_cloud_model(model: &str) -> AppResult<()> {
    if model.is_empty()
        || !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return Err(AppError::InvalidInput(
            "The transcription model name may contain only ASCII letters, digits, '-' and '.'."
                .into(),
        ));
    }
    Ok(())
}

fn is_audio_expired(expires_at: &str) -> bool {
    DateTime::parse_from_rfc3339(expires_at)
        .is_ok_and(|parsed| parsed.with_timezone(&Utc) <= Utc::now())
}

fn open_engine(
    engine: &RetranscribeEngine,
    models: &ModelStore,
    whisper: &Arc<ModelHelper>,
    hints: SttHints,
) -> AppResult<OpenedStt> {
    match engine {
        RetranscribeEngine::Cloud { model } => {
            let key = secrets::load(SecretId::Deepgram)?.ok_or_else(|| {
                AppError::MissingApiKey("Add a Deepgram API key in Settings to transcribe.".into())
            })?;
            let provider = stt::cloud_provider(PrivacyMode::CloudFast)?;
            Ok(OpenedStt {
                provider,
                api_key: Some(key),
                model: model.clone(),
                hints,
            })
        }
        RetranscribeEngine::Local { model } => {
            let model_path = models.installed_path(*model).ok_or_else(|| {
                AppError::ModelMissing(
                    "Download that transcription model in Settings before using it.".into(),
                )
            })?;
            Ok(OpenedStt {
                provider: stt::local_provider(Arc::clone(whisper), model_path),
                api_key: None,
                model: String::new(),
                hints,
            })
        }
        RetranscribeEngine::AppleSpeech => {
            let status = stt::apple_speech_status_blocking(hints.language.as_deref());
            match status.availability {
                AppleSpeechAvailability::Ready => Ok(OpenedStt {
                    provider: stt::apple_speech_provider(),
                    api_key: None,
                    model: String::new(),
                    hints,
                }),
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

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::PathBuf,
        sync::{
            Arc, Mutex as StdMutex,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use chrono::Duration;
    use tempfile::TempDir;
    use tokio::sync::mpsc;

    use super::*;
    use crate::contracts::{
        AudioFrame, AudioLayout, MeetingStatus, NewMeeting, SegmentDraft, Settings, SttEvent,
        SttProvider, SttStreamRequest, Track,
    };

    struct TestEnv {
        _root: TempDir,
        audio_dir: PathBuf,
        store: Store,
        insights: Mutex<()>,
        retranscribing: Mutex<Option<String>>,
    }

    impl TestEnv {
        fn new(mode: PrivacyMode) -> Self {
            let root = TempDir::new().unwrap();
            let vault = root.path().join("vault");
            let audio_dir = root.path().join("audio");
            fs::create_dir_all(&vault).unwrap();
            fs::create_dir_all(&audio_dir).unwrap();
            let store = Store::open(&root.path().join("db.sqlite3"), &audio_dir).unwrap();
            store
                .save_settings(&Settings {
                    vault_path: Some(vault.to_string_lossy().into_owned()),
                    privacy_mode: mode,
                    echo_suppression: true,
                    ..Settings::default()
                })
                .unwrap();
            Self {
                _root: root,
                audio_dir,
                store,
                insights: Mutex::new(()),
                retranscribing: Mutex::new(None),
            }
        }

        fn meeting_with_audio(&self, local_only: bool, layout: AudioLayout) -> (String, PathBuf) {
            let meeting = self
                .store
                .create_meeting_in(
                    Some("Call"),
                    MeetingStatus::Ready,
                    &NewMeeting {
                        space: None,
                        local_only,
                        audio_layout: layout,
                        kind: Default::default(),
                    },
                )
                .unwrap();
            let audio_path = self.audio_dir.join(format!("{}.m4a", meeting.id));
            fs::write(&audio_path, b"audio-bytes").unwrap();
            self.store
                .finish_meeting(&meeting.id, 10, Some(&audio_path))
                .unwrap();
            self.store
                .insert_segments(
                    &meeting.id,
                    &[SegmentDraft {
                        track: Track::Others,
                        speaker_label: "Others".into(),
                        start_ms: 0,
                        end_ms: 1_000,
                        text: "old transcript".into(),
                        is_final: true,
                    }],
                )
                .unwrap();
            (meeting.id, audio_path)
        }
    }

    struct StubStt {
        result: StdMutex<Option<AppResult<Vec<SegmentDraft>>>>,
        last_request: Arc<StdMutex<Option<SttBatchRequest>>>,
        panic_on_call: bool,
    }

    impl SttProvider for StubStt {
        fn stream<'a>(
            &'a self,
            _request: SttStreamRequest,
            _frames: mpsc::Receiver<AudioFrame>,
            _events: mpsc::Sender<SttEvent>,
        ) -> BoxFuture<'a, AppResult<()>> {
            Box::pin(async { Ok(()) })
        }

        fn transcribe_file<'a>(
            &'a self,
            request: SttBatchRequest,
        ) -> BoxFuture<'a, AppResult<Vec<SegmentDraft>>> {
            *self.last_request.lock().unwrap() = Some(request);
            let panic_now = self.panic_on_call;
            let result = self
                .result
                .lock()
                .unwrap()
                .take()
                .unwrap_or_else(|| Ok(Vec::new()));
            Box::pin(async move {
                if panic_now {
                    panic!("provider boom");
                }
                result
            })
        }
    }

    fn ok_segment(text: &str) -> SegmentDraft {
        SegmentDraft {
            track: Track::Me,
            speaker_label: "Me".into(),
            start_ms: 100,
            end_ms: 900,
            text: text.into(),
            is_final: true,
        }
    }

    fn cloud_opts(model: &str, language: Option<&str>) -> RetranscribeOptions {
        RetranscribeOptions {
            engine: RetranscribeEngine::Cloud {
                model: model.into(),
            },
            language: language.map(Into::into),
        }
    }

    fn local_opts(model: ModelId, language: Option<&str>) -> RetranscribeOptions {
        RetranscribeOptions {
            engine: RetranscribeEngine::Local { model },
            language: language.map(Into::into),
        }
    }

    #[tokio::test]
    async fn enforces_every_precondition_in_exact_order() {
        let env = TestEnv::new(PrivacyMode::CloudFast);
        let opened = Arc::new(AtomicUsize::new(0));
        let stages = Arc::new(StdMutex::new(Vec::<(ImportStage, Option<String>)>::new()));

        let open_fn = |_engine: &RetranscribeEngine, hints: SttHints| -> AppResult<OpenedStt> {
            opened.fetch_add(1, Ordering::SeqCst);
            Ok(OpenedStt {
                provider: Box::new(StubStt {
                    result: StdMutex::new(Some(Ok(vec![ok_segment("new words")]))),
                    last_request: Arc::default(),
                    panic_on_call: false,
                }),
                api_key: None,
                model: "nova-3".into(),
                hints,
            })
        };
        let progress_fn = |stage: ImportStage, msg: Option<String>| {
            stages.lock().unwrap().push((stage, msg));
        };

        // 1. Missing meeting -> NotFound.
        let rec_none = || -> BoxFuture<'_, Option<String>> { Box::pin(async { None }) };
        let deps = RetranscribeDeps {
            store: &env.store,
            insights: &env.insights,
            retranscribing: &env.retranscribing,
            current_recording: &rec_none,
            open_provider: &open_fn,
            on_progress: &progress_fn,
        };
        let err = run_retranscribe(&deps, "missing", &cloud_opts("nova-3", None))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)), "{err:?}");

        // 2. Currently recording this meeting -> Busy (beats missing audio).
        let no_audio = env
            .store
            .create_meeting(Some("NoAudio"), MeetingStatus::Recording)
            .unwrap();
        let rec_this_id = no_audio.id.clone();
        let rec_this = || -> BoxFuture<'_, Option<String>> {
            let id = rec_this_id.clone();
            Box::pin(async move { Some(id) })
        };
        let deps_rec_this = RetranscribeDeps {
            current_recording: &rec_this,
            ..RetranscribeDeps {
                store: &env.store,
                insights: &env.insights,
                retranscribing: &env.retranscribing,
                current_recording: &rec_none,
                open_provider: &open_fn,
                on_progress: &progress_fn,
            }
        };
        let err = run_retranscribe(&deps_rec_this, &no_audio.id, &cloud_opts("nova-3", None))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Busy(_)), "{err:?}");

        // 3a. Audio path unset -> NotFound (even on a Local-Only meeting with cloud engine).
        let local_no_audio = env
            .store
            .create_meeting_in(
                Some("LocalNoAudio"),
                MeetingStatus::Ready,
                &NewMeeting {
                    local_only: true,
                    ..NewMeeting::default()
                },
            )
            .unwrap();
        let err = run_retranscribe(&deps, &local_no_audio.id, &cloud_opts("nova-3", None))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)), "{err:?}");

        // 3b. Audio expired -> NotFound.
        let (expired_id, _expired_path) = env.meeting_with_audio(true, AudioLayout::MeOthers);
        let past = (Utc::now() - Duration::hours(1)).to_rfc3339();
        env.store
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE meetings SET audio_expires_at = ?2 WHERE id = ?1",
                    rusqlite::params![&expired_id, &past],
                )
                .map_err(|e| AppError::Storage(e.to_string()))?;
                Ok(())
            })
            .unwrap();
        let err = run_retranscribe(&deps, &expired_id, &cloud_opts("nova-3", None))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)), "{err:?}");

        // 3c. Audio file deleted on disk -> NotFound.
        let (missing_file_id, missing_file_path) =
            env.meeting_with_audio(true, AudioLayout::MeOthers);
        fs::remove_file(&missing_file_path).unwrap();
        let err = run_retranscribe(&deps, &missing_file_id, &cloud_opts("nova-3", None))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)), "{err:?}");

        // 4. Privacy check runs BEFORE language/engine/provider.
        let (local_id, _) = env.meeting_with_audio(true, AudioLayout::MeOthers);
        let err = run_retranscribe(&deps, &local_id, &cloud_opts("bad model!", Some("zz")))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::PrivacyLocked(_)), "{err:?}");

        // 5a. Invalid language -> InvalidInput (beats busy retranscription).
        let (ok_id, _) = env.meeting_with_audio(false, AudioLayout::MeOthers);
        *env.retranscribing.lock().await = Some("other".into());
        let err = run_retranscribe(&deps, &ok_id, &cloud_opts("nova-3", Some("english")))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(_)), "{err:?}");

        // 5b. Invalid cloud model name and VoiceEmbedding -> InvalidInput.
        for bad_model in ["", "nova 3", "nova_3", "nova-3&foo=bar", "café"] {
            let err = run_retranscribe(&deps, &ok_id, &cloud_opts(bad_model, None))
                .await
                .unwrap_err();
            assert!(
                matches!(err, AppError::InvalidInput(_)),
                "{bad_model}: {err:?}"
            );
        }
        let err = run_retranscribe(&deps, &ok_id, &local_opts(ModelId::VoiceEmbedding, None))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(_)), "{err:?}");

        // 6. Another retranscription already running -> Busy.
        let err = run_retranscribe(&deps, &ok_id, &cloud_opts("nova-3", Some("en")))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Busy(_)), "{err:?}");
        *env.retranscribing.lock().await = None;

        // 7. Recording another meeting blocks local engine (Busy) but allows cloud engine.
        let rec_other = || -> BoxFuture<'_, Option<String>> {
            Box::pin(async { Some("some-other-meeting".to_owned()) })
        };
        let deps_other_rec = RetranscribeDeps {
            store: &env.store,
            insights: &env.insights,
            retranscribing: &env.retranscribing,
            current_recording: &rec_other,
            open_provider: &open_fn,
            on_progress: &progress_fn,
        };
        let err = run_retranscribe(
            &deps_other_rec,
            &ok_id,
            &local_opts(ModelId::WhisperBase, None),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::Busy(_)), "{err:?}");
        assert!(env.retranscribing.lock().await.is_none());
        assert_eq!(opened.load(Ordering::SeqCst), 0);

        // Cloud engine succeeds even while another meeting records.
        let updated =
            run_retranscribe(&deps_other_rec, &ok_id, &cloud_opts("nova-3.1", Some("de")))
                .await
                .unwrap();
        assert_eq!(updated.segments[0].text, "new words");
        assert_eq!(opened.load(Ordering::SeqCst), 1);
        assert!(env.retranscribing.lock().await.is_none());
        assert_eq!(
            *stages.lock().unwrap(),
            vec![(ImportStage::Transcribing, None), (ImportStage::Done, None),]
        );
    }

    #[tokio::test]
    async fn local_only_meeting_blocks_cloud_under_both_modes_with_zero_http_requests() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = Arc::clone(&hits);
        let server = tokio::spawn(async move {
            loop {
                let Ok((_sock, _)) = listener.accept().await else {
                    break;
                };
                hits_bg.fetch_add(1, Ordering::SeqCst);
            }
        });

        let open_calls = Arc::new(AtomicUsize::new(0));
        let open_fn = |engine: &RetranscribeEngine, hints: SttHints| -> AppResult<OpenedStt> {
            open_calls.fetch_add(1, Ordering::SeqCst);
            struct HttpPostingStt {
                url: String,
            }
            impl SttProvider for HttpPostingStt {
                fn stream<'a>(
                    &'a self,
                    _r: SttStreamRequest,
                    _f: mpsc::Receiver<AudioFrame>,
                    _e: mpsc::Sender<SttEvent>,
                ) -> BoxFuture<'a, AppResult<()>> {
                    Box::pin(async { Ok(()) })
                }
                fn transcribe_file<'a>(
                    &'a self,
                    _r: SttBatchRequest,
                ) -> BoxFuture<'a, AppResult<Vec<SegmentDraft>>> {
                    let url = self.url.clone();
                    Box::pin(async move {
                        let _ = reqwest::Client::new().post(url).send().await;
                        Ok(vec![ok_segment("should never happen")])
                    })
                }
            }
            Ok(OpenedStt {
                provider: Box::new(HttpPostingStt {
                    url: format!("http://{addr}/listen"),
                }),
                api_key: None,
                model: match engine {
                    RetranscribeEngine::Cloud { model } => model.clone(),
                    RetranscribeEngine::Local { .. } | RetranscribeEngine::AppleSpeech => {
                        String::new()
                    }
                },
                hints,
            })
        };

        let noop = |_s: ImportStage, _m: Option<String>| {};
        for mode in [PrivacyMode::CloudFast, PrivacyMode::LocalOnly] {
            let env = TestEnv::new(mode);
            let rec_none = || -> BoxFuture<'_, Option<String>> { Box::pin(async { None }) };
            let (id, _) = env.meeting_with_audio(true, AudioLayout::MeOthers);
            let deps = RetranscribeDeps {
                store: &env.store,
                insights: &env.insights,
                retranscribing: &env.retranscribing,
                current_recording: &rec_none,
                open_provider: &open_fn,
                on_progress: &noop,
            };
            let err = run_retranscribe(&deps, &id, &cloud_opts("nova-3", None))
                .await
                .unwrap_err();
            assert!(
                matches!(err, AppError::PrivacyLocked(_)),
                "{mode:?}: {err:?}"
            );
            assert!(env.retranscribing.lock().await.is_none());
        }

        // Also non-local meeting (created in CloudFast, then switched to LocalOnly) -> CloudBlocked, zero requests.
        let env = TestEnv::new(PrivacyMode::CloudFast);
        let rec_none = || -> BoxFuture<'_, Option<String>> { Box::pin(async { None }) };
        let (id, _) = env.meeting_with_audio(false, AudioLayout::Mixed);
        let mut settings = env.store.settings().unwrap();
        settings.privacy_mode = PrivacyMode::LocalOnly;
        env.store.save_settings(&settings).unwrap();
        let deps = RetranscribeDeps {
            store: &env.store,
            insights: &env.insights,
            retranscribing: &env.retranscribing,
            current_recording: &rec_none,
            open_provider: &open_fn,
            on_progress: &noop,
        };
        let err = run_retranscribe(&deps, &id, &cloud_opts("nova-3", None))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::CloudBlocked(_)), "{err:?}");

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(open_calls.load(Ordering::SeqCst), 0);
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        server.abort();
    }

    #[tokio::test]
    async fn forwards_layout_and_clears_busy_flag_on_empty_error_and_panic() {
        let env = TestEnv::new(PrivacyMode::CloudFast);
        let (id, _) = env.meeting_with_audio(false, AudioLayout::MeOthers);
        let rec_none = || -> BoxFuture<'_, Option<String>> { Box::pin(async { None }) };
        let stages = Arc::new(StdMutex::new(Vec::<ImportStage>::new()));
        let progress_fn = |stage: ImportStage, _msg: Option<String>| {
            stages.lock().unwrap().push(stage);
        };

        // 1. Empty segments fail, keep old transcript, emit Failed, clear flag.
        let last_req = Arc::new(StdMutex::new(None));
        let last_req_clone = Arc::clone(&last_req);
        let open_empty = |_e: &RetranscribeEngine, hints: SttHints| -> AppResult<OpenedStt> {
            Ok(OpenedStt {
                provider: Box::new(StubStt {
                    result: StdMutex::new(Some(Ok(vec![ok_segment("   ")]))),
                    last_request: Arc::clone(&last_req_clone),
                    panic_on_call: false,
                }),
                api_key: None,
                model: "nova-3".into(),
                hints,
            })
        };
        let deps = RetranscribeDeps {
            store: &env.store,
            insights: &env.insights,
            retranscribing: &env.retranscribing,
            current_recording: &rec_none,
            open_provider: &open_empty,
            on_progress: &progress_fn,
        };
        let err = run_retranscribe(&deps, &id, &cloud_opts("nova-3", Some("fr")))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Transcription(_)), "{err:?}");
        assert!(env.retranscribing.lock().await.is_none());
        assert_eq!(
            env.store.meeting(&id).unwrap().segments[0].text,
            "old transcript"
        );
        let req = last_req.lock().unwrap().take().unwrap();
        assert_eq!(req.layout, AudioLayout::MeOthers);
        assert!(req.echo_suppression);
        assert_eq!(req.hints.language.as_deref(), Some("fr"));
        assert_eq!(
            *stages.lock().unwrap(),
            vec![ImportStage::Transcribing, ImportStage::Failed]
        );

        // 2. Panic inside provider still clears `retranscribing` via Drop guard.
        use futures_util::FutureExt;
        let open_panic = |_e: &RetranscribeEngine, hints: SttHints| -> AppResult<OpenedStt> {
            Ok(OpenedStt {
                provider: Box::new(StubStt {
                    result: StdMutex::new(None),
                    last_request: Arc::default(),
                    panic_on_call: true,
                }),
                api_key: None,
                model: "nova-3".into(),
                hints,
            })
        };
        let deps_panic = RetranscribeDeps {
            store: &env.store,
            insights: &env.insights,
            retranscribing: &env.retranscribing,
            current_recording: &rec_none,
            open_provider: &open_panic,
            on_progress: &progress_fn,
        };
        let caught = std::panic::AssertUnwindSafe(run_retranscribe(
            &deps_panic,
            &id,
            &cloud_opts("nova-3", None),
        ))
        .catch_unwind()
        .await;
        assert!(caught.is_err());
        assert!(env.retranscribing.lock().await.is_none());
    }

    #[test]
    fn apple_speech_is_a_valid_retranscribe_engine() {
        assert!(validate_engine(&RetranscribeEngine::AppleSpeech).is_ok());
        let options: RetranscribeOptions =
            serde_json::from_str(r#"{"engine":{"kind":"apple_speech"},"language":"en"}"#).unwrap();
        assert_eq!(options.engine, RetranscribeEngine::AppleSpeech);
    }
}
