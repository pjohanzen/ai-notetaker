//! Offline transcription with whisper.cpp. Owned by `offline-stt`.
//!
//! `WhisperLocalProvider` runs in the app and cuts audio into utterances; `helper_handler`
//! runs in the helper process and owns the model. See `helper.rs` for why.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::{
    audio::{
        GatedRecording,
        reader::{Channel, RecordingReader},
    },
    contracts::{
        AppError, AppResult, AudioFrame, AudioLayout, BoxFuture, STT_SAMPLE_RATE_HZ, SegmentDraft,
        SttBatchRequest, SttConnection, SttEvent, SttHints, SttProvider, SttStatusEvent,
        SttStreamRequest, Track,
    },
    helper::{Handler, ModelHelper},
};

use super::glossary::{prompt_sentence, prompt_terms, repeats_prompt};

const SAMPLES_PER_MS: usize = (STT_SAMPLE_RATE_HZ / 1_000) as usize;
const PAUSE_CUT_MS: i64 = 500;
const MAX_LIVE_CLIP_MS: i64 = 28_000;
const IDLE_CLOSE_MS: i64 = 800;
const MIN_CLIP_MS: i64 = 300;
const MAX_QUEUE_MS: i64 = 5 * 60 * 1_000;
const MAX_FILE_PIECE_MS: i64 = 30_000;
const QUIET_SEARCH_WINDOW_MS: i64 = 4_000;
const MAX_CONSECUTIVE_FAILURES: u32 = 3;
/// Text is dropped only when Whisper both hears no speech and doubts its own words. On short
/// clips the first score alone is unreliable: real two-second phrases reach 0.52.
const NO_SPEECH_THRESHOLD: f32 = 0.6;
const DOUBTFUL_TEXT_THRESHOLD: f32 = 0.5;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HelperRequest {
    model_path: String,
    /// What the prompt is made of. The helper builds it, and drops text that only repeats it.
    #[serde(default)]
    terms: Vec<String>,
    /// One of `STT_LANGUAGES`; `None` detects the language.
    #[serde(default)]
    language: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct HelperSegment {
    start_ms: i64,
    end_ms: i64,
    text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct HelperResponse {
    segments: Vec<HelperSegment>,
}

/// What helps recognize a clip.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ClipHints {
    terms: Vec<String>,
    language: Option<&'static str>,
}

impl ClipHints {
    /// `InvalidInput` for a language Whisper is not offered for.
    fn new(hints: &SttHints) -> AppResult<Self> {
        Ok(Self {
            terms: prompt_terms(&hints.terms),
            language: super::check_language(hints.language.as_deref())?,
        })
    }
}

trait ClipTranscriber: Send + Sync {
    fn transcribe(
        &self,
        model_path: &Path,
        hints: &ClipHints,
        samples: &[f32],
    ) -> AppResult<Vec<HelperSegment>>;
}

struct ModelHelperTranscriber {
    helper: Arc<ModelHelper>,
}

impl ClipTranscriber for ModelHelperTranscriber {
    fn transcribe(
        &self,
        model_path: &Path,
        hints: &ClipHints,
        samples: &[f32],
    ) -> AppResult<Vec<HelperSegment>> {
        let request = HelperRequest {
            model_path: model_path.to_string_lossy().into_owned(),
            terms: hints.terms.clone(),
            language: hints.language.map(str::to_owned),
        };
        let raw = self.helper.call(&request, samples)?;
        let parsed: HelperResponse = serde_json::from_slice(&raw).map_err(|_| {
            AppError::LocalModel("The local model returned an unreadable response.".into())
        })?;
        Ok(parsed.segments)
    }
}

#[derive(Debug, Clone, Copy)]
struct StreamConfig {
    /// Load the model at the start, so the first words do not wait for it and a broken model
    /// is reported right away.
    warm_up: bool,
    pause_cut_ms: i64,
    max_clip_ms: i64,
    idle_close_ms: i64,
    min_clip_ms: i64,
    max_queue_ms: i64,
    quiet_search_window_ms: i64,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            warm_up: false,
            pause_cut_ms: PAUSE_CUT_MS,
            max_clip_ms: MAX_LIVE_CLIP_MS,
            idle_close_ms: IDLE_CLOSE_MS,
            min_clip_ms: MIN_CLIP_MS,
            max_queue_ms: MAX_QUEUE_MS,
            quiet_search_window_ms: QUIET_SEARCH_WINDOW_MS,
        }
    }
}

pub(crate) struct WhisperLocalProvider {
    transcriber: Arc<dyn ClipTranscriber>,
    model_path: PathBuf,
    stream_config: StreamConfig,
}

impl WhisperLocalProvider {
    pub(crate) fn new(helper: Arc<ModelHelper>, model_path: PathBuf) -> Self {
        Self {
            transcriber: Arc::new(ModelHelperTranscriber { helper }),
            model_path,
            stream_config: StreamConfig {
                warm_up: true,
                ..StreamConfig::default()
            },
        }
    }

    #[cfg(test)]
    fn with_transcriber(
        transcriber: Arc<dyn ClipTranscriber>,
        model_path: PathBuf,
        stream_config: StreamConfig,
    ) -> Self {
        Self {
            transcriber,
            model_path,
            stream_config,
        }
    }
}

impl SttProvider for WhisperLocalProvider {
    fn stream<'a>(
        &'a self,
        request: SttStreamRequest,
        frames: mpsc::Receiver<AudioFrame>,
        events: mpsc::Sender<SttEvent>,
    ) -> BoxFuture<'a, AppResult<()>> {
        // `api_key`, `model`, and `diarize` are ignored for local Whisper.
        let track = request.track;
        let hints = match ClipHints::new(&request.hints) {
            Ok(hints) => hints,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        let transcriber = Arc::clone(&self.transcriber);
        let model_path = self.model_path.clone();
        let config = self.stream_config;
        Box::pin(run_stream(
            transcriber,
            model_path,
            hints,
            track,
            config,
            frames,
            events,
        ))
    }

    fn transcribe_file<'a>(
        &'a self,
        request: SttBatchRequest,
    ) -> BoxFuture<'a, AppResult<Vec<SegmentDraft>>> {
        let transcriber = Arc::clone(&self.transcriber);
        let model_path = self.model_path.clone();
        let audio_path = request.audio_path;
        let hints = ClipHints::new(&request.hints);
        let (layout, echo_suppression) = (request.layout, request.echo_suppression);
        let min_clip_ms = self.stream_config.min_clip_ms;
        Box::pin(async move {
            let hints = hints?;
            tokio::task::spawn_blocking(move || {
                if !audio_path.exists() {
                    return Err(AppError::NotFound(
                        "The audio file to transcribe could not be found.".into(),
                    ));
                }
                let run = FileRun {
                    transcriber: &*transcriber,
                    model_path: &model_path,
                    hints: &hints,
                    max_piece_ms: MAX_FILE_PIECE_MS,
                    search_window_ms: QUIET_SEARCH_WINDOW_MS,
                    min_clip_ms,
                };
                match layout {
                    AudioLayout::Mixed => {
                        let mut reader = RecordingReader::open(&audio_path)?;
                        let duration_ms = reader.duration_ms();
                        run.transcribe(duration_ms, Track::Others, |start_ms, len_ms| {
                            reader.read(start_ms, len_ms, Channel::Mix)
                        })
                    }
                    AudioLayout::MeOthers => {
                        transcribe_me_others(&run, &audio_path, echo_suppression)
                    }
                }
            })
            .await
            .map_err(|error| AppError::LocalModel(format!("Transcription task stopped: {error}")))?
        })
    }
}

// ------------------------------------------------------------ live stream

struct AudioClip {
    start_ms: i64,
    end_ms: i64,
    samples: Vec<f32>,
}

struct ClipMeta {
    start_ms: i64,
    end_ms: i64,
}

#[derive(Default)]
struct UtteranceBuffer {
    start_ms: i64,
    samples: Vec<f32>,
}

impl UtteranceBuffer {
    fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    fn end_ms(&self) -> i64 {
        self.start_ms
            .saturating_add(samples_to_ms(self.samples.len()))
    }

    fn push_frame(&mut self, frame: &AudioFrame, config: &StreamConfig) -> Vec<AudioClip> {
        let mut ready = Vec::new();
        if frame.samples.is_empty() {
            return ready;
        }
        let max_samples = ms_to_samples(config.max_clip_ms);

        if !self.is_empty() {
            let gap_ms = frame.start_ms.saturating_sub(self.end_ms());
            if gap_ms >= config.pause_cut_ms {
                if let Some(clip) = self.take() {
                    ready.push(clip);
                }
            } else if gap_ms > 0 {
                let gap_samples = ms_to_samples(gap_ms);
                if self.samples.len().saturating_add(gap_samples) >= max_samples {
                    // Cutting at an existing short pause avoids splitting a word.
                    if let Some(clip) = self.take() {
                        ready.push(clip);
                    }
                } else {
                    self.samples.resize(self.samples.len() + gap_samples, 0.0);
                }
            }
        }

        if self.is_empty() {
            self.start_ms = frame.start_ms;
        }
        self.samples
            .extend(frame.samples.iter().map(|&s| f32::from(s) / 32_768.0));

        while self.samples.len() >= max_samples && max_samples > 0 {
            let search_window = ms_to_samples(config.quiet_search_window_ms).min(max_samples / 2);
            let search_start = max_samples.saturating_sub(search_window);
            let split =
                find_quiet_split(&self.samples[..max_samples], search_start, SAMPLES_PER_MS);
            let split = split.clamp(1, self.samples.len());
            let remainder = self.samples.split_off(split);
            let left_samples = std::mem::replace(&mut self.samples, remainder);
            let clip_start = self.start_ms;
            let clip_end = clip_start.saturating_add(samples_to_ms(left_samples.len()));
            self.start_ms = clip_end;
            ready.push(AudioClip {
                start_ms: clip_start,
                end_ms: clip_end,
                samples: left_samples,
            });
        }

        ready
    }

    fn take(&mut self) -> Option<AudioClip> {
        if self.is_empty() {
            return None;
        }
        let samples = std::mem::take(&mut self.samples);
        let start_ms = self.start_ms;
        let end_ms = start_ms.saturating_add(samples_to_ms(samples.len()));
        Some(AudioClip {
            start_ms,
            end_ms,
            samples,
        })
    }
}

async fn run_stream(
    transcriber: Arc<dyn ClipTranscriber>,
    model_path: PathBuf,
    hints: ClipHints,
    track: Track,
    config: StreamConfig,
    mut frames: mpsc::Receiver<AudioFrame>,
    events: mpsc::Sender<SttEvent>,
) -> AppResult<()> {
    if !emit_status(&events, track, SttConnection::Connecting, None).await {
        return Ok(());
    }

    let min_clip_samples = ms_to_samples(config.min_clip_ms);
    let max_queue_samples = ms_to_samples(config.max_queue_ms);
    let idle_close = Duration::from_millis(config.idle_close_ms.max(0) as u64);

    let mut buffer = UtteranceBuffer::default();
    let mut queue: VecDeque<AudioClip> = VecDeque::new();
    let mut queued_samples = 0_usize;
    let mut overflow_reported = false;
    let mut idle_deadline: Option<tokio::time::Instant> = None;
    let mut frames_closed = false;
    let mut connected = false;
    let mut consecutive_failures = 0_u32;
    let mut in_flight: Option<(
        ClipMeta,
        tokio::task::JoinHandle<AppResult<Vec<HelperSegment>>>,
    )> = config.warm_up.then(|| {
        let (t, path) = (Arc::clone(&transcriber), model_path.clone());
        let hints = hints.clone();
        (
            ClipMeta {
                start_ms: 0,
                end_ms: 0,
            },
            // The helper answers a clip without audio once its model is loaded.
            tokio::task::spawn_blocking(move || t.transcribe(&path, &hints, &[])),
        )
    });

    loop {
        if in_flight.is_none()
            && let Some(clip) = queue.pop_front()
        {
            queued_samples = queued_samples.saturating_sub(clip.samples.len());
            let meta = ClipMeta {
                start_ms: clip.start_ms,
                end_ms: clip.end_ms,
            };
            let t = Arc::clone(&transcriber);
            let path = model_path.clone();
            let hints = hints.clone();
            let samples = clip.samples;
            let handle = tokio::task::spawn_blocking(move || t.transcribe(&path, &hints, &samples));
            in_flight = Some((meta, handle));
        }

        if frames_closed && buffer.is_empty() && queue.is_empty() && in_flight.is_none() {
            let _ = emit_status(&events, track, SttConnection::Closed, None).await;
            return Ok(());
        }

        let current_conn = if connected {
            SttConnection::Live
        } else {
            SttConnection::Connecting
        };

        tokio::select! {
            maybe_frame = frames.recv(), if !frames_closed => {
                match maybe_frame {
                    Some(frame) => {
                        if frame.samples.is_empty() {
                            continue;
                        }
                        let ready = buffer.push_frame(&frame, &config);
                        for clip in ready {
                            if !enqueue_clip(
                                &mut queue,
                                &mut queued_samples,
                                clip,
                                min_clip_samples,
                                max_queue_samples,
                                &mut overflow_reported,
                                track,
                                current_conn,
                                &events,
                            ).await {
                                return Ok(());
                            }
                        }
                        idle_deadline = Some(tokio::time::Instant::now() + idle_close);
                    }
                    None => {
                        frames_closed = true;
                        idle_deadline = None;
                        if let Some(clip) = buffer.take()
                            && !enqueue_clip(
                                &mut queue,
                                &mut queued_samples,
                                clip,
                                min_clip_samples,
                                max_queue_samples,
                                &mut overflow_reported,
                                track,
                                current_conn,
                                &events,
                            ).await
                        {
                            return Ok(());
                        }
                    }
                }
            }
            () = async {
                if let Some(deadline) = idle_deadline {
                    tokio::time::sleep_until(deadline).await;
                } else {
                    std::future::pending::<()>().await;
                }
            }, if idle_deadline.is_some() && !frames_closed => {
                idle_deadline = None;
                if let Some(clip) = buffer.take()
                    && !enqueue_clip(
                        &mut queue,
                        &mut queued_samples,
                        clip,
                        min_clip_samples,
                        max_queue_samples,
                        &mut overflow_reported,
                        track,
                        current_conn,
                        &events,
                    ).await
                {
                    return Ok(());
                }
            }
            outcome = async {
                if let Some((_, handle)) = in_flight.as_mut() {
                    handle.await
                } else {
                    std::future::pending().await
                }
            }, if in_flight.is_some() => {
                let Some((meta, _)) = in_flight.take() else {
                    continue;
                };
                let result = match outcome {
                    Ok(res) => res,
                    Err(join_err) => Err(AppError::LocalModel(format!(
                        "Transcription task stopped: {join_err}"
                    ))),
                };
                match result {
                    Ok(segments) => {
                        consecutive_failures = 0;
                        if !connected {
                            connected = true;
                            if !emit_status(&events, track, SttConnection::Live, None).await {
                                return Ok(());
                            }
                        }
                        for seg in map_segments(segments, meta, track) {
                            if events.send(SttEvent::Segment(seg)).await.is_err() {
                                return Ok(());
                            }
                        }
                    }
                    Err(error) => {
                        consecutive_failures = consecutive_failures.saturating_add(1);
                        if consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                            return Err(error);
                        }
                        let conn = if connected {
                            SttConnection::Live
                        } else {
                            SttConnection::Connecting
                        };
                        if !emit_status(&events, track, conn, Some(error.to_string())).await {
                            return Ok(());
                        }
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn enqueue_clip(
    queue: &mut VecDeque<AudioClip>,
    queued_samples: &mut usize,
    clip: AudioClip,
    min_clip_samples: usize,
    max_queue_samples: usize,
    overflow_reported: &mut bool,
    track: Track,
    connection: SttConnection,
    events: &mpsc::Sender<SttEvent>,
) -> bool {
    if clip.samples.len() < min_clip_samples || clip.samples.is_empty() {
        return true;
    }
    while !queue.is_empty() && queued_samples.saturating_add(clip.samples.len()) > max_queue_samples
    {
        if let Some(dropped) = queue.pop_front() {
            *queued_samples = queued_samples.saturating_sub(dropped.samples.len());
            if !*overflow_reported {
                *overflow_reported = true;
                if !emit_status(
                    events,
                    track,
                    connection,
                    Some("Local transcription fell behind and dropped older audio.".into()),
                )
                .await
                {
                    return false;
                }
            }
        }
    }
    if clip.samples.len() <= max_queue_samples {
        *queued_samples = queued_samples.saturating_add(clip.samples.len());
        queue.push_back(clip);
    }
    true
}

async fn emit_status(
    events: &mpsc::Sender<SttEvent>,
    track: Track,
    connection: SttConnection,
    message: Option<String>,
) -> bool {
    events
        .send(SttEvent::Status(SttStatusEvent {
            track,
            connection,
            message,
        }))
        .await
        .is_ok()
}

// ------------------------------------------------------------ file batch

/// How a finished file is cut into pieces for the model.
struct FileRun<'a> {
    transcriber: &'a dyn ClipTranscriber,
    model_path: &'a Path,
    hints: &'a ClipHints,
    max_piece_ms: i64,
    search_window_ms: i64,
    min_clip_ms: i64,
}

impl FileRun<'_> {
    fn transcribe(
        &self,
        duration_ms: i64,
        track: Track,
        read_piece: impl FnMut(i64, i64) -> AppResult<Vec<f32>>,
    ) -> AppResult<Vec<SegmentDraft>> {
        transcribe_reader(self, duration_ms, track, read_piece)
    }
}

/// A recording: each channel on its own, so `Me` and `Others` stay apart, merged by time. With
/// `echo_suppression`, `Me` goes through the speaker-bleed gate first, reading both channels in
/// step; each reader holds one piece at a time.
fn transcribe_me_others(
    run: &FileRun<'_>,
    audio_path: &Path,
    echo_suppression: bool,
) -> AppResult<Vec<SegmentDraft>> {
    let mut others = RecordingReader::open(audio_path)?;
    let duration_ms = others.duration_ms();
    let mut me = RecordingReader::open(audio_path)?;
    let mut segments = if echo_suppression {
        let mut beside = RecordingReader::open(audio_path)?;
        let mut gated = GatedRecording::new(|from: usize, count: usize| {
            let (start_ms, len_ms) = (samples_to_ms(from), samples_to_ms(count));
            Ok((
                to_pcm(&me.read(start_ms, len_ms, Channel::Me)?),
                to_pcm(&beside.read(start_ms, len_ms, Channel::Others)?),
            ))
        });
        run.transcribe(duration_ms, Track::Me, |start_ms, len_ms| {
            let piece = gated.samples(ms_to_samples(start_ms), ms_to_samples(len_ms))?;
            Ok(piece.iter().map(|&s| f32::from(s) / 32_768.0).collect())
        })?
    } else {
        run.transcribe(duration_ms, Track::Me, |start_ms, len_ms| {
            me.read(start_ms, len_ms, Channel::Me)
        })?
    };
    segments.extend(
        run.transcribe(duration_ms, Track::Others, |start_ms, len_ms| {
            others.read(start_ms, len_ms, Channel::Others)
        })?,
    );
    // Stable: at the same moment, the user's words come first.
    segments.sort_by_key(|segment| segment.start_ms);
    Ok(segments)
}

fn to_pcm(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|&s| (s * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16)
        .collect()
}

fn transcribe_reader(
    run: &FileRun<'_>,
    duration_ms: i64,
    track: Track,
    mut read_piece: impl FnMut(i64, i64) -> AppResult<Vec<f32>>,
) -> AppResult<Vec<SegmentDraft>> {
    let FileRun {
        transcriber,
        model_path,
        hints,
        max_piece_ms,
        search_window_ms,
        min_clip_ms,
    } = *run;
    let mut out = Vec::new();
    let mut cursor_ms = 0_i64;
    let min_samples = ms_to_samples(min_clip_ms);

    while cursor_ms < duration_ms {
        let remaining_ms = duration_ms.saturating_sub(cursor_ms);
        let request_ms = remaining_ms.min(max_piece_ms);
        let samples = read_piece(cursor_ms, request_ms)?;
        if samples.is_empty() {
            break;
        }
        let is_last = remaining_ms <= max_piece_ms || samples.len() < ms_to_samples(request_ms);
        let split = if is_last {
            samples.len()
        } else {
            let search = ms_to_samples(search_window_ms).min(samples.len() / 2);
            let search_start = samples.len().saturating_sub(search);
            let raw_split = find_quiet_split(&samples, search_start, SAMPLES_PER_MS);
            // Align to 1 ms boundaries to prevent cumulative drift on long files.
            let aligned = (raw_split / SAMPLES_PER_MS) * SAMPLES_PER_MS;
            aligned.clamp(SAMPLES_PER_MS.min(samples.len()), samples.len())
        };

        let slice = &samples[..split];
        let slice_ms = samples_to_ms(slice.len());
        if slice.len() >= min_samples {
            let meta = ClipMeta {
                start_ms: cursor_ms,
                end_ms: cursor_ms.saturating_add(slice_ms),
            };
            let segments = transcriber.transcribe(model_path, hints, slice)?;
            out.extend(map_segments(segments, meta, track));
        }

        if is_last || slice_ms == 0 {
            break;
        }
        cursor_ms = cursor_ms.saturating_add(slice_ms);
    }

    Ok(out)
}

// --------------------------------------------------------------- helpers

fn ms_to_samples(ms: i64) -> usize {
    if ms <= 0 {
        return 0;
    }
    usize::try_from(ms.saturating_mul(SAMPLES_PER_MS as i64)).unwrap_or(usize::MAX)
}

fn samples_to_ms(samples: usize) -> i64 {
    i64::try_from(samples / SAMPLES_PER_MS).unwrap_or(i64::MAX)
}

/// Finds the sample index of the quietest 50 ms window within `[search_start, samples.len()]`.
fn find_quiet_split(samples: &[f32], search_start: usize, min_split: usize) -> usize {
    let window = (STT_SAMPLE_RATE_HZ as usize) / 20; // 50 ms
    let step = (STT_SAMPLE_RATE_HZ as usize) / 100; // 10 ms
    let start = search_start.max(min_split);
    if samples.len() <= start.saturating_add(window) {
        return samples.len();
    }
    let mut best_center = samples.len();
    let mut best_energy = f32::INFINITY;
    let mut pos = start;
    while pos + window <= samples.len() {
        let energy: f32 = samples[pos..pos + window].iter().map(|s| s * s).sum();
        if energy < best_energy {
            best_energy = energy;
            best_center = pos + window / 2;
        }
        pos += step;
    }
    best_center
}

fn speaker_label(track: Track) -> String {
    match track {
        Track::Me => "Me".to_owned(),
        Track::Others => "Others".to_owned(),
    }
}

fn map_segments(segments: Vec<HelperSegment>, meta: ClipMeta, track: Track) -> Vec<SegmentDraft> {
    let duration_ms = meta.end_ms.saturating_sub(meta.start_ms);
    let label = speaker_label(track);
    segments
        .into_iter()
        .filter_map(|seg| {
            let text = seg.text.trim().to_owned();
            if text.is_empty() {
                return None;
            }
            let rel_start = seg.start_ms.clamp(0, duration_ms);
            let rel_end = seg.end_ms.clamp(rel_start, duration_ms);
            Some(SegmentDraft {
                track,
                speaker_label: label.clone(),
                start_ms: meta.start_ms.saturating_add(rel_start),
                end_ms: meta.start_ms.saturating_add(rel_end),
                text,
                is_final: true,
            })
        })
        .collect()
}

fn filter_segment_text(
    raw: &str,
    no_speech: f32,
    confidence: f32,
    prompt_terms: &[String],
) -> Option<String> {
    let silent = no_speech >= NO_SPEECH_THRESHOLD;
    let unsure = confidence < DOUBTFUL_TEXT_THRESHOLD;
    if silent && unsure {
        return None;
    }
    let cleaned = strip_bracketed_tags(raw);
    // Text that could be the prompt coming back needs only one doubtful score to go.
    if cleaned.is_empty() || ((silent || unsure) && repeats_prompt(&cleaned, prompt_terms)) {
        None
    } else {
        Some(cleaned)
    }
}

/// Drops balanced `[...]` sound tags (such as `[BLANK_AUDIO]` or `[MUSIC]`) and collapses spaces.
fn strip_bracketed_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut depth = 0_usize;
    let mut buf = String::new();
    for ch in input.chars() {
        match ch {
            '[' => {
                depth = depth.saturating_add(1);
                buf.push(ch);
            }
            ']' if depth > 0 => {
                depth -= 1;
                buf.push(ch);
                if depth == 0 {
                    buf.clear();
                }
            }
            _ if depth > 0 => buf.push(ch),
            _ => out.push(ch),
        }
    }
    // Preserve any unmatched opening bracket text rather than discarding speech.
    if !buf.is_empty() {
        out.push_str(&buf);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ------------------------------------------------------------ helper side

#[cfg(target_os = "macos")]
pub(crate) fn helper_handler() -> Handler {
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext};

    whisper_rs::install_logging_hooks();
    let mut loaded: Option<(PathBuf, WhisperContext)> = None;
    // Kept between clips: whisper-rs never frees the language string `set_language` makes, so it
    // is made once per language rather than once per clip.
    let mut base: Option<(Option<&'static str>, FullParams<'static, 'static>)> = None;

    Box::new(move |json, samples| {
        let req: HelperRequest = serde_json::from_slice(json).map_err(|error| {
            AppError::LocalModel(format!("Invalid transcription request: {error}"))
        })?;
        let model_path = PathBuf::from(&req.model_path);

        if loaded.as_ref().map(|(path, _)| path) != Some(&model_path) {
            // Drop any previous model before loading the new one.
            loaded = None;
            let ctx = load_context(&model_path)?;
            loaded = Some((model_path, ctx));
        }

        if samples.is_empty() {
            return serde_json::to_vec(&HelperResponse {
                segments: Vec::new(),
            })
            .map_err(|error| AppError::LocalModel(error.to_string()));
        }

        let Some((_, ctx)) = loaded.as_ref() else {
            return Err(AppError::LocalModel("Model failed to load.".into()));
        };

        let mut state = ctx.create_state().map_err(|error| {
            AppError::LocalModel(format!("Could not create transcription state: {error}"))
        })?;

        let chosen = prompt_terms(&req.terms);
        // As tokens, not `set_initial_prompt`: whisper-rs never frees the string that makes, so
        // it would grow with every clip. whisper.cpp treats the two alike. No text has more
        // tokens than bytes, and whisper-rs cannot be told that a buffer was too small.
        let prompt = prompt_sentence(&chosen)
            .and_then(|sentence| ctx.tokenize(&sentence, sentence.len() + 16).ok())
            .unwrap_or_default();

        let language = super::check_language(req.language.as_deref())?;
        if base
            .as_ref()
            .is_none_or(|(current, _)| *current != language)
        {
            let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
            params.set_no_context(true);
            // `None` detects the language.
            params.set_language(language);
            params.set_print_special(false);
            params.set_print_progress(false);
            params.set_print_realtime(false);
            params.set_print_timestamps(false);
            params.set_suppress_blank(true);
            params.set_suppress_nst(true);
            base = Some((language, params));
        }
        let Some((_, template)) = base.as_ref() else {
            return Err(AppError::LocalModel(
                "Transcription settings are missing.".into(),
            ));
        };
        let mut params: FullParams<'static, '_> = template.clone();
        if !prompt.is_empty() {
            params.set_tokens(&prompt);
        }

        state
            .full(params, samples)
            .map_err(|error| AppError::LocalModel(format!("Transcription failed: {error}")))?;

        let clip_duration_ms = samples_to_ms(samples.len());
        let mut segments = Vec::new();
        for seg in state.as_iter() {
            let Ok(raw_text) = seg.to_str_lossy() else {
                continue;
            };
            let tokens = (0..seg.n_tokens()).filter_map(|index| seg.get_token(index));
            let (sum, count) = tokens.fold((0.0_f32, 0.0_f32), |(sum, count), token| {
                (sum + token.token_probability(), count + 1.0)
            });
            let confidence = sum / count.max(1.0);
            let Some(text) =
                filter_segment_text(&raw_text, seg.no_speech_probability(), confidence, &chosen)
            else {
                continue;
            };
            // whisper.cpp timestamps are in 10 ms units.
            let start_ms = seg
                .start_timestamp()
                .saturating_mul(10)
                .clamp(0, clip_duration_ms);
            let end_ms = seg
                .end_timestamp()
                .saturating_mul(10)
                .clamp(start_ms, clip_duration_ms);
            segments.push(HelperSegment {
                start_ms,
                end_ms,
                text,
            });
        }

        serde_json::to_vec(&HelperResponse { segments })
            .map_err(|error| AppError::LocalModel(error.to_string()))
    })
}

#[cfg(target_os = "macos")]
fn load_context(path: &Path) -> AppResult<whisper_rs::WhisperContext> {
    use whisper_rs::{WhisperContext, WhisperContextParameters};

    let path_str = path.to_str().ok_or_else(|| {
        AppError::LocalModel("Model path contains invalid UTF-8 characters.".into())
    })?;

    let mut gpu = WhisperContextParameters::default();
    gpu.use_gpu(true).flash_attn(true);
    if let Ok(ctx) = WhisperContext::new_with_params(path_str, gpu) {
        return Ok(ctx);
    }

    let mut cpu = WhisperContextParameters::default();
    cpu.use_gpu(false).flash_attn(false);
    WhisperContext::new_with_params(path_str, cpu).map_err(|error| {
        AppError::LocalModel(format!("Could not load the transcription model: {error}"))
    })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn helper_handler() -> Handler {
    Box::new(|_, _| {
        Err(AppError::LocalModel(
            "Offline Whisper requires macOS.".into(),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    struct RecordedCall {
        hints: ClipHints,
        samples: Vec<f32>,
    }

    type FakeHandler = Box<dyn Fn(usize, &[f32]) -> AppResult<Vec<HelperSegment>> + Send + Sync>;

    struct FakeTranscriber {
        calls: Mutex<Vec<RecordedCall>>,
        handler: FakeHandler,
    }

    impl FakeTranscriber {
        fn new(
            handler: impl Fn(usize, &[f32]) -> AppResult<Vec<HelperSegment>> + Send + Sync + 'static,
        ) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                handler: Box::new(handler),
            })
        }

        fn call_count(&self) -> usize {
            self.calls.lock().unwrap().len()
        }

        fn call_lengths_ms(&self) -> Vec<i64> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .map(|c| samples_to_ms(c.samples.len()))
                .collect()
        }
    }

    impl ClipTranscriber for FakeTranscriber {
        fn transcribe(
            &self,
            _model_path: &Path,
            hints: &ClipHints,
            samples: &[f32],
        ) -> AppResult<Vec<HelperSegment>> {
            let idx = {
                let mut calls = self.calls.lock().unwrap();
                let idx = calls.len();
                calls.push(RecordedCall {
                    hints: hints.clone(),
                    samples: samples.to_vec(),
                });
                idx
            };
            (self.handler)(idx, samples)
        }
    }

    fn frame(start_ms: i64, duration_ms: i64, amp: i16) -> AudioFrame {
        AudioFrame {
            start_ms,
            samples: vec![amp; ms_to_samples(duration_ms)],
        }
    }

    async fn collect_events(mut rx: mpsc::Receiver<SttEvent>) -> Vec<SttEvent> {
        let mut out = Vec::new();
        while let Some(ev) = rx.recv().await {
            out.push(ev);
        }
        out
    }

    #[test]
    fn drops_sound_tags_and_text_that_is_probably_not_speech() {
        let sure = |text: &str| filter_segment_text(text, 0.1, 0.9, &[]);
        assert_eq!(sure("[BLANK_AUDIO]"), None);
        assert_eq!(
            sure("[MUSIC] hello [laughter] world"),
            Some("hello world".into())
        );
        assert_eq!(sure("   [  ]  "), None);
        assert_eq!(sure("a [unclosed"), Some("a [unclosed".into()));
        // One doubtful score is not enough to throw away someone's words.
        assert_eq!(filter_segment_text("Thank you.", 0.9, 0.3, &[]), None);
        assert!(filter_segment_text("Sounds good.", 0.9, 0.7, &[]).is_some());
        assert!(filter_segment_text("Sounds good.", 0.1, 0.3, &[]).is_some());
    }

    #[tokio::test]
    async fn the_language_reaches_every_clip_and_an_unknown_one_is_refused() {
        let fake = FakeTranscriber::new(|_, _| Ok(Vec::new()));
        let provider = WhisperLocalProvider::with_transcriber(
            fake.clone(),
            PathBuf::from("unused.bin"),
            StreamConfig::default(),
        );
        let request = |language: &str| SttStreamRequest {
            api_key: None,
            model: String::new(),
            track: Track::Me,
            diarize: false,
            hints: SttHints {
                language: Some(language.into()),
                terms: Vec::new(),
            },
        };

        let (frames, frame_rx) = mpsc::channel(4);
        let (event_tx, events) = mpsc::channel(16);
        frames.send(frame(0, 600, 1_000)).await.unwrap();
        drop(frames);
        provider
            .stream(request("fr"), frame_rx, event_tx)
            .await
            .unwrap();
        drop(collect_events(events).await);
        assert_eq!(fake.call_count(), 1);
        assert_eq!(fake.calls.lock().unwrap()[0].hints.language, Some("fr"));

        for bad in ["xx", "EN", "en\0", ""] {
            let (_frames, frame_rx) = mpsc::channel(1);
            let (event_tx, _events) = mpsc::channel(4);
            let error = provider
                .stream(request(bad), frame_rx, event_tx)
                .await
                .unwrap_err();
            assert!(matches!(error, AppError::InvalidInput(_)), "{bad:?}");
            let error = provider
                .transcribe_file(SttBatchRequest {
                    api_key: None,
                    model: String::new(),
                    audio_path: PathBuf::from("/nonexistent.m4a"),
                    hints: request(bad).hints,
                    layout: AudioLayout::Mixed,
                    echo_suppression: false,
                })
                .await
                .unwrap_err();
            assert!(matches!(error, AppError::InvalidInput(_)), "{bad:?}");
        }
        assert_eq!(fake.call_count(), 1, "nothing reached the model");
    }

    #[test]
    fn a_prompt_handed_back_is_dropped_when_either_score_is_doubtful() {
        let terms = vec!["Acme".to_owned(), "Zed".to_owned()];
        let kept = |text: &str, no_speech, confidence| {
            filter_segment_text(text, no_speech, confidence, &terms).is_some()
        };
        assert!(!kept("Acme, Zed.", 0.9, 0.9));
        assert!(!kept(" This conversation may mention Zed, Acme.", 0.1, 0.3));
        assert!(!kept("[MUSIC] Acme", 0.7, 0.9));
        // Said clearly, the same words are speech; a doubtful sentence of one's own stays.
        assert!(kept("Acme, Zed.", 0.1, 0.9));
        assert!(kept("Acme is late.", 0.9, 0.9));
        assert!(kept("Acme is late.", 0.1, 0.3));
    }

    #[tokio::test]
    async fn goes_live_before_anyone_speaks() {
        let fake = FakeTranscriber::new(|_, _| Ok(Vec::new()));
        let config = StreamConfig {
            warm_up: true,
            ..StreamConfig::default()
        };
        let (frames, frame_rx) = mpsc::channel(4);
        let (event_tx, mut events) = mpsc::channel(8);
        let task = tokio::spawn(run_stream(
            fake.clone(),
            PathBuf::from("unused.bin"),
            ClipHints::default(),
            Track::Others,
            config,
            frame_rx,
            event_tx,
        ));
        for expected in [SttConnection::Connecting, SttConnection::Live] {
            match events.recv().await {
                Some(SttEvent::Status(status)) => assert_eq!(status.connection, expected),
                other => panic!("expected {expected:?}, got {other:?}"),
            }
        }
        assert_eq!(fake.call_lengths_ms(), [0]);
        drop(frames);
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn cuts_on_pause_skips_short_clips_and_maps_times_across_gaps() {
        let fake = FakeTranscriber::new(|idx, samples| {
            let dur = samples_to_ms(samples.len());
            Ok(vec![HelperSegment {
                // Intentionally exceed clip bounds on one end to verify clamping.
                start_ms: -50,
                end_ms: dur + 500,
                text: format!("clip-{idx}"),
            }])
        });
        let provider = WhisperLocalProvider::with_transcriber(
            fake.clone(),
            PathBuf::from("unused.bin"),
            StreamConfig::default(),
        );
        let (ftx, frx) = mpsc::channel(16);
        let (etx, erx) = mpsc::channel(32);

        let task = tokio::spawn(async move {
            provider
                .stream(
                    SttStreamRequest {
                        api_key: Some(crate::contracts::ApiKey::new("ignored")),
                        model: "ignored".into(),
                        track: Track::Me,
                        diarize: true,
                        hints: SttHints {
                            language: None,
                            terms: vec!["Acme".into(), "bad\0term".into()],
                        },
                    },
                    frx,
                    etx,
                )
                .await
        });

        // First utterance: 0..500 ms (two contiguous frames).
        ftx.send(frame(0, 250, 1000)).await.unwrap();
        ftx.send(frame(250, 250, 1000)).await.unwrap();
        // Short clip after 600 ms pause: 1100..1300 ms (200 ms < 300 ms -> skipped).
        ftx.send(frame(1_100, 200, 1000)).await.unwrap();
        // Real clip after 700 ms pause: 2000..2600 ms (plus 200 ms short gap -> 2800..3200 ms).
        ftx.send(frame(2_000, 600, 1000)).await.unwrap();
        ftx.send(frame(2_800, 400, 1000)).await.unwrap();
        drop(ftx);

        task.await.unwrap().unwrap();
        let events = collect_events(erx).await;

        assert_eq!(fake.call_count(), 2);
        // Every clip carries the glossary, without the term that no C string could hold.
        assert!(
            fake.calls
                .lock()
                .unwrap()
                .iter()
                .all(|call| call.hints.terms == ["Acme"] && call.hints.language.is_none())
        );
        let segments: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                SttEvent::Segment(s) => Some(s),
                _ => None,
            })
            .collect();
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].track, Track::Me);
        assert_eq!(segments[0].speaker_label, "Me");
        assert!(segments[0].is_final);
        assert_eq!((segments[0].start_ms, segments[0].end_ms), (0, 500));
        assert_eq!(segments[0].text, "clip-0");

        assert_eq!((segments[1].start_ms, segments[1].end_ms), (2_000, 3_200));
        assert_eq!(segments[1].text, "clip-1");

        let statuses: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                SttEvent::Status(s) => Some(s.connection),
                _ => None,
            })
            .collect();
        assert_eq!(
            statuses,
            vec![
                SttConnection::Connecting,
                SttConnection::Live,
                SttConnection::Closed
            ]
        );
    }

    #[tokio::test]
    async fn cuts_long_utterance_at_quietest_recent_point() {
        let fake = FakeTranscriber::new(|idx, _| {
            Ok(vec![HelperSegment {
                start_ms: 0,
                end_ms: 100,
                text: format!("part-{idx}"),
            }])
        });
        let config = StreamConfig {
            max_clip_ms: 2_000,
            quiet_search_window_ms: 1_000,
            min_clip_ms: 100,
            ..StreamConfig::default()
        };
        let provider = WhisperLocalProvider::with_transcriber(
            fake.clone(),
            PathBuf::from("unused.bin"),
            config,
        );
        let (ftx, frx) = mpsc::channel(16);
        let (etx, erx) = mpsc::channel(16);

        let task = tokio::spawn(async move {
            provider
                .stream(
                    SttStreamRequest {
                        api_key: None,
                        model: String::new(),
                        track: Track::Others,
                        diarize: false,
                        hints: Default::default(),
                    },
                    frx,
                    etx,
                )
                .await
        });

        // 2.2 s utterance with a quiet 100 ms valley at 1.4..1.5 s.
        let mut samples = vec![8_000_i16; ms_to_samples(2_200)];
        for s in &mut samples[ms_to_samples(1_400)..ms_to_samples(1_500)] {
            *s = 0;
        }
        ftx.send(AudioFrame {
            start_ms: 0,
            samples,
        })
        .await
        .unwrap();
        drop(ftx);

        task.await.unwrap().unwrap();
        let events = collect_events(erx).await;
        let lens = fake.call_lengths_ms();
        assert_eq!(lens.len(), 2);
        assert!(
            (lens[0] - 1_425).abs() <= 60,
            "expected cut inside quiet valley around 1400-1500 ms, got {}",
            lens[0]
        );
        assert_eq!(lens[0] + lens[1], 2_200);

        let segments: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                SttEvent::Segment(s) => Some(s),
                _ => None,
            })
            .collect();
        assert_eq!(segments[0].speaker_label, "Others");
        assert_eq!(segments[0].start_ms, 0);
        assert_eq!(segments[1].start_ms, lens[0]);
    }

    #[tokio::test]
    async fn closes_utterance_on_idle_timeout() {
        let fake = FakeTranscriber::new(|_, _| {
            Ok(vec![HelperSegment {
                start_ms: 0,
                end_ms: 200,
                text: "idle-flushed".into(),
            }])
        });
        let config = StreamConfig {
            idle_close_ms: 60,
            ..StreamConfig::default()
        };
        let provider = WhisperLocalProvider::with_transcriber(
            fake.clone(),
            PathBuf::from("unused.bin"),
            config,
        );
        let (ftx, frx) = mpsc::channel(8);
        let (etx, mut erx) = mpsc::channel(16);

        let task = tokio::spawn(async move {
            provider
                .stream(
                    SttStreamRequest {
                        api_key: None,
                        model: String::new(),
                        track: Track::Me,
                        diarize: false,
                        hints: Default::default(),
                    },
                    frx,
                    etx,
                )
                .await
        });

        // Send one frame and keep `ftx` open.
        ftx.send(frame(100, 400, 1000)).await.unwrap();

        let got = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match erx.recv().await {
                    Some(SttEvent::Segment(seg)) => break seg,
                    Some(_) => continue,
                    None => panic!("channel closed before idle flush"),
                }
            }
        })
        .await
        .expect("idle flush timed out");

        assert_eq!(got.text, "idle-flushed");
        assert_eq!(got.start_ms, 100);
        drop(ftx);
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn drains_during_slow_call_overflow_drops_oldest_and_reports_once() {
        let release = Arc::new(AtomicBool::new(false));
        let first_started = Arc::new(AtomicBool::new(false));
        let release_bg = Arc::clone(&release);
        let started_bg = Arc::clone(&first_started);

        let fake = FakeTranscriber::new(move |idx, samples| {
            if idx == 0 {
                started_bg.store(true, Ordering::Release);
                while !release_bg.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            let marker = (samples[0] * 32_768.0).round() as i16;
            Ok(vec![HelperSegment {
                start_ms: 0,
                end_ms: 100,
                text: format!("m-{marker}"),
            }])
        });
        let config = StreamConfig {
            pause_cut_ms: 100,
            min_clip_ms: 200,
            max_queue_ms: 1_000, // room for 2 clips of 400 ms each
            ..StreamConfig::default()
        };
        let provider = WhisperLocalProvider::with_transcriber(
            fake.clone(),
            PathBuf::from("unused.bin"),
            config,
        );
        let (ftx, frx) = mpsc::channel(32);
        let (etx, erx) = mpsc::channel(64);

        let task = tokio::spawn(async move {
            provider
                .stream(
                    SttStreamRequest {
                        api_key: None,
                        model: String::new(),
                        track: Track::Others,
                        diarize: false,
                        hints: Default::default(),
                    },
                    frx,
                    etx,
                )
                .await
        });

        // Send clip 1 (amplitude 1) and wait until it is blocked in spawn_blocking.
        ftx.send(frame(0, 400, 1)).await.unwrap();
        ftx.send(frame(600, 400, 2)).await.unwrap();
        while !first_started.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // While clip 1 is stuck, send clips 3, 4, 5 — queue holds 2, so oldest (2, 3) drop.
        ftx.send(frame(1_200, 400, 3)).await.unwrap();
        ftx.send(frame(1_800, 400, 4)).await.unwrap();
        ftx.send(frame(2_400, 400, 5)).await.unwrap();
        drop(ftx);
        // Give the loop a moment to drain the channel and process overflow before releasing.
        tokio::time::sleep(Duration::from_millis(50)).await;
        release.store(true, Ordering::Release);

        task.await.unwrap().unwrap();
        let events = collect_events(erx).await;
        let texts: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                SttEvent::Segment(s) => Some(s.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec!["m-1", "m-4", "m-5"]);

        let overflow_warnings = events
            .iter()
            .filter(|e| match e {
                SttEvent::Status(s) => s.message.as_deref().is_some_and(|m| m.contains("dropped")),
                _ => false,
            })
            .count();
        assert_eq!(overflow_warnings, 1, "overflow must be reported only once");
    }

    #[tokio::test]
    async fn failure_retries_next_clip_and_three_in_a_row_fail_stream() {
        // Case 1: fail, fail, succeed, fail -> stream finishes Ok.
        let fake_recover = FakeTranscriber::new(|idx, _| match idx {
            0 | 1 | 3 => Err(AppError::LocalModel("boom".into())),
            _ => Ok(vec![HelperSegment {
                start_ms: 0,
                end_ms: 100,
                text: "recovered".into(),
            }]),
        });
        let provider = WhisperLocalProvider::with_transcriber(
            fake_recover,
            PathBuf::from("unused.bin"),
            StreamConfig {
                pause_cut_ms: 100,
                min_clip_ms: 200,
                ..StreamConfig::default()
            },
        );
        let (ftx, frx) = mpsc::channel(16);
        let (etx, erx) = mpsc::channel(32);
        let task = tokio::spawn(async move {
            provider
                .stream(
                    SttStreamRequest {
                        api_key: None,
                        model: String::new(),
                        track: Track::Me,
                        diarize: false,
                        hints: Default::default(),
                    },
                    frx,
                    etx,
                )
                .await
        });
        for i in 0..4_i64 {
            ftx.send(frame(i * 600, 300, 100)).await.unwrap();
        }
        drop(ftx);
        task.await.unwrap().unwrap();
        let events = collect_events(erx).await;
        assert!(events.iter().any(|e| match e {
            SttEvent::Segment(s) => s.text == "recovered",
            _ => false,
        }));

        // Case 2: three consecutive failures end the stream with an error.
        let count = Arc::new(AtomicUsize::new(0));
        let count_bg = Arc::clone(&count);
        let fake_fail = FakeTranscriber::new(move |_, _| {
            count_bg.fetch_add(1, Ordering::AcqRel);
            Err(AppError::LocalModel("broken".into()))
        });
        let provider2 = WhisperLocalProvider::with_transcriber(
            fake_fail,
            PathBuf::from("unused.bin"),
            StreamConfig {
                pause_cut_ms: 100,
                min_clip_ms: 200,
                ..StreamConfig::default()
            },
        );
        let (ftx, frx) = mpsc::channel(16);
        let (etx, _erx) = mpsc::channel(32);
        let task = tokio::spawn(async move {
            provider2
                .stream(
                    SttStreamRequest {
                        api_key: None,
                        model: String::new(),
                        track: Track::Me,
                        diarize: false,
                        hints: Default::default(),
                    },
                    frx,
                    etx,
                )
                .await
        });
        for i in 0..4_i64 {
            ftx.send(frame(i * 600, 300, 100)).await.unwrap();
        }
        drop(ftx);
        assert!(matches!(task.await.unwrap(), Err(AppError::LocalModel(_))));
        assert_eq!(count.load(Ordering::Acquire), 3);
    }

    #[test]
    fn transcribe_file_splits_into_quiet_pieces_with_exact_offsets() {
        let total_ms = 65_000_i64;
        let fake = FakeTranscriber::new(|idx, samples| {
            Ok(vec![HelperSegment {
                start_ms: 100,
                end_ms: samples_to_ms(samples.len()).saturating_sub(100),
                text: format!("piece-{idx}"),
            }])
        });
        let mut piece_lens = Vec::new();
        let run = FileRun {
            transcriber: &*fake,
            model_path: Path::new("unused.bin"),
            hints: &ClipHints::default(),
            max_piece_ms: MAX_FILE_PIECE_MS,
            search_window_ms: QUIET_SEARCH_WINDOW_MS,
            min_clip_ms: MIN_CLIP_MS,
        };
        let segments = run
            .transcribe(total_ms, Track::Others, |start_ms, len_ms| {
                let mut buf = vec![0.5_f32; ms_to_samples(len_ms)];
                // Place a quiet gap around 28,000 ms and 56,000 ms in meeting time.
                for valley in [28_000_i64, 56_000_i64] {
                    if valley >= start_ms && valley + 100 <= start_ms + len_ms {
                        let s = ms_to_samples(valley - start_ms);
                        let e = ms_to_samples(valley + 100 - start_ms);
                        for v in &mut buf[s..e] {
                            *v = 0.0;
                        }
                    }
                }
                piece_lens.push((start_ms, len_ms));
                Ok(buf)
            })
            .unwrap();

        assert_eq!(segments.len(), 3);
        assert!(segments.iter().all(|s| s.track == Track::Others));
        assert!(segments.iter().all(|s| s.speaker_label == "Others"));
        assert!(segments.iter().all(|s| s.is_final));
        assert!(piece_lens.iter().all(|(_, len)| *len <= MAX_FILE_PIECE_MS));

        let call_lens = fake.call_lengths_ms();
        assert!(
            (call_lens[0] - 28_025).abs() <= 60,
            "cut 0 at {}",
            call_lens[0]
        );
        assert_eq!(segments[0].start_ms, 100);
        assert_eq!(segments[1].start_ms, call_lens[0] + 100);
        assert_eq!(segments[2].start_ms, call_lens[0] + call_lens[1] + 100);
        assert_eq!(call_lens.iter().sum::<i64>(), total_ms);
    }

    /// A 16 kHz stereo WAV: left is `Me`, right is `Others`.
    fn write_stereo_wav(path: &Path, left: &[i16], right: &[i16]) {
        let data_len = (left.len() * 4) as u32;
        let mut buf = Vec::with_capacity(44 + data_len as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_len).to_le_bytes());
        buf.extend_from_slice(b"WAVEfmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&2u16.to_le_bytes());
        buf.extend_from_slice(&STT_SAMPLE_RATE_HZ.to_le_bytes());
        buf.extend_from_slice(&(STT_SAMPLE_RATE_HZ * 4).to_le_bytes());
        buf.extend_from_slice(&4u16.to_le_bytes());
        buf.extend_from_slice(&16u16.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_len.to_le_bytes());
        for (l, r) in left.iter().zip(right) {
            buf.extend_from_slice(&l.to_le_bytes());
            buf.extend_from_slice(&r.to_le_bytes());
        }
        std::fs::write(path, buf).unwrap();
    }

    /// Noise in bursts of 150 ms with 100 ms pauses, like syllables.
    fn bursts(seed: u32, len: usize, amp: f32) -> Vec<f32> {
        let mut state = seed | 1;
        (0..len)
            .map(|i| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                let on = (i % 4_000) < 2_400;
                if on {
                    (state as f32 / u32::MAX as f32 * 2.0 - 1.0) * amp
                } else {
                    0.0
                }
            })
            .collect()
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_recording_keeps_its_two_tracks_and_gates_the_echo_offline() {
        let rate = STT_SAMPLE_RATE_HZ as usize;
        let len = 40 * rate;
        let pcm = |v: &[f32]| -> Vec<i16> { v.iter().map(|s| (s * 32_767.0) as i16).collect() };
        // Others speak all along; the user speaks only from 30 s, well above the echo.
        let others = bursts(7, len, 0.3);
        let lag = rate * 40 / 1_000;
        let mut me: Vec<f32> = (0..len)
            .map(|i| i.checked_sub(lag).map_or(0.0, |j| others[j] * 0.5))
            .collect();
        let voice = bursts(11, len, 0.6);
        for i in 30 * rate..len {
            me[i] += voice[i];
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("call.wav");
        write_stereo_wav(&path, &pcm(&me), &pcm(&others));

        // Words from the first loud sample of a clip on; nothing for a clip without one.
        let fake = FakeTranscriber::new(|_, samples| {
            Ok(samples
                .iter()
                .position(|s| s.abs() > 0.05)
                .map(|first| {
                    vec![HelperSegment {
                        start_ms: samples_to_ms(first),
                        end_ms: samples_to_ms(samples.len()),
                        text: "words".into(),
                    }]
                })
                .unwrap_or_default())
        });
        let provider = WhisperLocalProvider::with_transcriber(
            fake.clone(),
            PathBuf::from("unused.bin"),
            StreamConfig::default(),
        );
        let request = |echo_suppression| SttBatchRequest {
            api_key: None,
            model: String::new(),
            audio_path: path.clone(),
            hints: SttHints::default(),
            layout: AudioLayout::MeOthers,
            echo_suppression,
        };

        let plain = provider.transcribe_file(request(false)).await.unwrap();
        let me_plain: Vec<_> = plain.iter().filter(|s| s.track == Track::Me).collect();
        assert!(
            me_plain.iter().any(|s| s.start_ms < 30_000),
            "the echo is heard as Me"
        );
        assert!(
            plain
                .iter()
                .any(|s| s.track == Track::Others && s.speaker_label == "Others")
        );
        assert!(plain.windows(2).all(|w| w[0].start_ms <= w[1].start_ms));

        let first_gated_call = fake.call_count();
        let gated = provider.transcribe_file(request(true)).await.unwrap();
        // The first clip of each run is `Me` from the start. Past the gate's first second of
        // learning, the gated one holds only what is left of the echo.
        let level = |call: usize| {
            let calls = fake.calls.lock().unwrap();
            let clip = &calls[call].samples[2 * rate..26 * rate];
            (clip.iter().map(|s| s * s).sum::<f32>() / clip.len() as f32).sqrt()
        };
        let (plain_level, gated_level) = (level(0), level(first_gated_call));
        assert!(plain_level > 0.05, "{plain_level}");
        assert!(
            gated_level < plain_level / 10.0,
            "{gated_level} vs {plain_level}"
        );
        let me_gated: Vec<_> = gated.iter().filter(|s| s.track == Track::Me).collect();
        assert!(
            me_gated.iter().any(|s| s.start_ms >= 30_000),
            "the user is kept"
        );
        assert!(me_gated.iter().all(|s| s.speaker_label == "Me"));
        // Others are not touched by the gate.
        let others_of = |segments: &[SegmentDraft]| -> Vec<SegmentDraft> {
            segments
                .iter()
                .filter(|s| s.track == Track::Others)
                .cloned()
                .collect()
        };
        assert_eq!(others_of(&gated), others_of(&plain));
        assert!(gated.windows(2).all(|w| w[0].start_ms <= w[1].start_ms));
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires NOTETAKER_TEST_WHISPER_MODEL and NOTETAKER_TEST_WHISPER_WAV"]
    fn real_whisper_handler_transcribes_wav() {
        let model_path = std::env::var("NOTETAKER_TEST_WHISPER_MODEL")
            .expect("set NOTETAKER_TEST_WHISPER_MODEL");
        let wav_path =
            std::env::var("NOTETAKER_TEST_WHISPER_WAV").expect("set NOTETAKER_TEST_WHISPER_WAV");
        let wav = std::fs::read(&wav_path).unwrap();
        let data_pos = wav
            .windows(4)
            .position(|w| w == b"data")
            .expect("missing data chunk")
            + 8;
        let samples: Vec<f32> = wav[data_pos..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| f32::from(i16::from_le_bytes([c[0], c[1]])) / 32_768.0)
            .collect();

        let mut handler = helper_handler();
        let req = serde_json::to_vec(&HelperRequest {
            model_path,
            language: std::env::var("NOTETAKER_TEST_WHISPER_LANGUAGE").ok(),
            terms: std::env::var("NOTETAKER_TEST_WHISPER_TERMS")
                .map(|terms| terms.split(',').map(str::to_owned).collect())
                .unwrap_or_default(),
        })
        .unwrap();
        let raw = handler(&req, &samples).unwrap();
        let resp: HelperResponse = serde_json::from_slice(&raw).unwrap();
        assert!(!resp.segments.is_empty(), "expected non-empty transcript");
        let joined = resp
            .segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        println!("Whisper segments: {:?}", resp.segments);
        assert!(!joined.trim().is_empty());
    }
}
