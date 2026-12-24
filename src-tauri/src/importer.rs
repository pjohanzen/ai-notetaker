//! Turns an audio file into a meeting. One pipeline for the Import button and the Audio Inbox.

use std::path::Path;

use crate::{
    contracts::{
        ApiKey, AppError, AppResult, AudioLayout, ImportStage, Meeting, MeetingStatus,
        SttBatchRequest, SttHints, SttProvider,
    },
    storage::Store,
    stt,
};

pub const IMPORT_EXTENSIONS: [&str; 4] = ["mp3", "mp4", "m4a", "wav"];

pub fn is_importable(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            IMPORT_EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

pub fn check_importable(path: &Path) -> AppResult<()> {
    if is_importable(path) {
        return Ok(());
    }
    Err(AppError::InvalidInput(
        "Only MP3, MP4, M4A and WAV files can be imported.".into(),
    ))
}

/// A ready speech-to-text provider, as `SttEngine::open` returns it, and what helps it.
pub struct OpenedStt {
    pub provider: Box<dyn SttProvider>,
    pub api_key: Option<ApiKey>,
    pub model: String,
    pub hints: SttHints,
}

pub type OnStage<'a> = &'a (dyn Fn(ImportStage) + Send + Sync);

/// Converts `source` to the app's own recording at `dest`, transcribes it, and marks the meeting
/// ready. `source` is only read. On an error the meeting is marked failed; once converted, the
/// audio stays with it, so that it can be transcribed again.
///
/// Can run again for a meeting whose import was cut off: audio already converted is used as it is.
pub async fn run(
    store: &Store,
    meeting_id: &str,
    source: &Path,
    dest: &Path,
    stt: OpenedStt,
    on_stage: OnStage<'_>,
) -> AppResult<Meeting> {
    let result = convert_and_transcribe(store, meeting_id, source, dest, stt, on_stage).await;
    if result.is_err() {
        let _ = store.set_status(meeting_id, MeetingStatus::Failed);
    }
    result
}

async fn convert_and_transcribe(
    store: &Store,
    meeting_id: &str,
    source: &Path,
    dest: &Path,
    stt: OpenedStt,
    on_stage: OnStage<'_>,
) -> AppResult<Meeting> {
    let before = store.meeting(meeting_id)?;
    let converted = before.meeting.audio_path.as_deref().map(Path::new) == Some(dest)
        && dest.symlink_metadata().is_ok_and(|meta| meta.is_file());
    let duration_sec = if converted {
        before.meeting.duration_sec
    } else {
        on_stage(ImportStage::Converting);
        let duration_ms = stt::convert_to_m4a(source, dest).await.inspect_err(|_| {
            let _ = std::fs::remove_file(dest);
        })?;
        let duration_sec = u32::try_from(duration_ms / 1000).unwrap_or(0);
        store.attach_audio(meeting_id, duration_sec, dest)?;
        duration_sec
    };

    // Cut off between the last two steps: the transcript is already in.
    if before.segments.is_empty() {
        on_stage(ImportStage::Transcribing);
        let segments = stt
            .provider
            .transcribe_file(SttBatchRequest {
                api_key: stt.api_key,
                model: stt.model,
                audio_path: dest.to_path_buf(),
                hints: stt.hints,
                layout: AudioLayout::Mixed,
                echo_suppression: false,
            })
            .await?;
        store.insert_segments(meeting_id, &segments)?;
    }
    store.finish_meeting(meeting_id, duration_sec, Some(dest))
}

#[cfg(test)]
mod tests {
    use std::{
        f32::consts::TAU,
        fs,
        path::PathBuf,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use tempfile::TempDir;
    use tokio::sync::mpsc;

    use super::*;
    use crate::contracts::{
        AudioFrame, BoxFuture, SegmentDraft, Settings, SttEvent, SttStreamRequest, Track,
    };

    /// Says one sentence, or fails.
    struct FakeStt {
        works: bool,
        calls: Arc<AtomicUsize>,
    }

    impl SttProvider for FakeStt {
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
            self.calls.fetch_add(1, Ordering::SeqCst);
            assert!(request.audio_path.is_file());
            assert_eq!(request.layout, AudioLayout::Mixed);
            let works = self.works;
            Box::pin(async move {
                if !works {
                    return Err(AppError::Network("offline".into()));
                }
                Ok(vec![SegmentDraft {
                    track: Track::Others,
                    speaker_label: "Speaker 1".into(),
                    start_ms: 0,
                    end_ms: 900,
                    text: "Hello there.".into(),
                    is_final: true,
                }])
            })
        }
    }

    struct Env {
        _root: TempDir,
        store: Store,
        source: PathBuf,
        dest: PathBuf,
        calls: Arc<AtomicUsize>,
    }

    impl Env {
        fn new() -> Self {
            let root = TempDir::new().unwrap();
            let (vault, audio) = (root.path().join("vault"), root.path().join("audio"));
            fs::create_dir_all(&vault).unwrap();
            fs::create_dir_all(&audio).unwrap();
            let store = Store::open(&root.path().join("db.sqlite3"), &audio).unwrap();
            store
                .save_settings(&Settings {
                    vault_path: Some(vault.to_string_lossy().into_owned()),
                    ..Settings::default()
                })
                .unwrap();
            let source = root.path().join("memo.wav");
            fs::write(&source, one_second_tone()).unwrap();
            Self {
                dest: audio.join("m.m4a"),
                _root: root,
                store,
                source,
                calls: Arc::default(),
            }
        }

        async fn run(
            &self,
            meeting_id: &str,
            works: bool,
            stages: &Mutex<Vec<ImportStage>>,
        ) -> AppResult<Meeting> {
            let stt = OpenedStt {
                provider: Box::new(FakeStt {
                    works,
                    calls: Arc::clone(&self.calls),
                }),
                api_key: None,
                model: String::new(),
                hints: SttHints::default(),
            };
            let on_stage = |stage| stages.lock().unwrap().push(stage);
            run(
                &self.store,
                meeting_id,
                &self.source,
                &self.dest,
                stt,
                &on_stage,
            )
            .await
        }
    }

    /// A 16 kHz mono WAV with a tone in it.
    fn one_second_tone() -> Vec<u8> {
        let samples =
            (0..16_000).map(|n| ((n as f32 * 440.0 * TAU / 16_000.0).sin() * 8_000.0) as i16);
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend((36_u32 + 32_000).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16_u32.to_le_bytes());
        wav.extend(1_u16.to_le_bytes());
        wav.extend(1_u16.to_le_bytes());
        wav.extend(16_000_u32.to_le_bytes());
        wav.extend(32_000_u32.to_le_bytes());
        wav.extend(2_u16.to_le_bytes());
        wav.extend(16_u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(32_000_u32.to_le_bytes());
        for sample in samples {
            wav.extend(sample.to_le_bytes());
        }
        wav
    }

    #[test]
    fn only_audio_and_video_files_the_mac_reads_are_importable() {
        for good in ["a.mp3", "b.MP4", "c.M4a", "/x/d.wav"] {
            assert!(is_importable(Path::new(good)), "{good}");
        }
        for bad in ["a", "a.md", "a.m4a.icloud", ".m4a", "a.aiff"] {
            assert!(!is_importable(Path::new(bad)), "{bad}");
        }
    }

    #[tokio::test]
    async fn a_failed_transcription_keeps_the_audio_and_a_second_run_finishes() {
        let env = Env::new();
        let bytes = fs::read(&env.source).unwrap();
        let id = env
            .store
            .create_meeting(Some("Memo"), MeetingStatus::Processing)
            .unwrap()
            .id;
        let stages = Mutex::new(Vec::new());

        let failed = env.run(&id, false, &stages).await;
        assert!(matches!(failed, Err(AppError::Network(_))), "{failed:?}");
        let meeting = env.store.meeting(&id).unwrap().meeting;
        assert_eq!(meeting.status, MeetingStatus::Failed);
        assert_eq!(meeting.audio_path.as_deref(), env.dest.to_str());
        assert_eq!(meeting.duration_sec, 1);
        assert!(meeting.audio_expires_at.is_some());

        let done = env.run(&id, true, &stages).await.unwrap();
        assert_eq!(done.status, MeetingStatus::Ready);
        assert_eq!(env.store.meeting(&id).unwrap().segments.len(), 1);
        // Converted once, transcribed twice.
        assert_eq!(
            *stages.lock().unwrap(),
            [
                ImportStage::Converting,
                ImportStage::Transcribing,
                ImportStage::Transcribing
            ]
        );
        // A run after the transcript is in neither calls the provider nor repeats a segment.
        env.run(&id, true, &stages).await.unwrap();
        assert_eq!(env.calls.load(Ordering::SeqCst), 2);
        assert_eq!(env.store.meeting(&id).unwrap().segments.len(), 1);
        assert_eq!(fs::read(&env.source).unwrap(), bytes);
    }

    #[tokio::test]
    async fn a_file_without_audio_fails_and_leaves_nothing_behind() {
        let env = Env::new();
        fs::write(&env.source, b"not audio at all").unwrap();
        let id = env
            .store
            .create_meeting(Some("Broken"), MeetingStatus::Processing)
            .unwrap()
            .id;
        let stages = Mutex::new(Vec::new());
        assert!(env.run(&id, true, &stages).await.is_err());
        let meeting = env.store.meeting(&id).unwrap().meeting;
        assert_eq!(meeting.status, MeetingStatus::Failed);
        assert_eq!(meeting.audio_path, None);
        assert!(!env.dest.exists());
        assert_eq!(env.calls.load(Ordering::SeqCst), 0);
    }
}
