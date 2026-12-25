//! Apple Speech (`SpeechAnalyzer` / `SpeechTranscriber`) on-device transcription.
//!
//! The Swift bridge in `swift/SpeechAnalyzerBridge.swift` is weak-linked so older macOS versions
//! still launch. Every operation checks honest availability first and owns a RAII guard around
//! the Swift session handle, so dropping the future on cancellation always cancels and frees it.

use std::{
    collections::VecDeque,
    ffi::{CStr, CString, c_char, c_void},
    sync::{Arc, Mutex},
};

use tokio::sync::mpsc;

use crate::{
    audio::{
        GatedRecording,
        reader::{Channel, RecordingReader},
    },
    contracts::{
        AppError, AppResult, AppleSpeechAvailability, AppleSpeechStatus, AudioFrame, AudioLayout,
        BoxFuture, STT_EVENT_CHANNEL_CAPACITY, STT_SAMPLE_RATE_HZ, SegmentDraft, SttBatchRequest,
        SttConnection, SttEvent, SttHints, SttProvider, SttStatusEvent, SttStreamRequest, Track,
    },
};

use super::clock::StreamClock;

const STATUS_READY: i32 = 0;
const STATUS_ASSET_REQUIRED: i32 = 1;
const STATUS_REQUIRES_MACOS_26: i32 = 2;
const STATUS_UNAVAILABLE: i32 = 3;

const SAMPLES_PER_MS: usize = (STT_SAMPLE_RATE_HZ / 1_000) as usize;
/// Batch recordings are read in fixed windows like the Whisper path's 30 s pieces, so memory
/// stays bounded by one window regardless of meeting length.
const FILE_WINDOW_MS: i64 = 30_000;
/// Audio is pushed to the session in 100 ms chunks, matching the live streaming path.
const PUSH_FRAME_SAMPLES: usize = (STT_SAMPLE_RATE_HZ as usize) / 10;
const ERROR_BUFFER_LEN: usize = 512;
/// Safe bound on glossary terms passed to `AnalysisContext.contextualStrings[.general]`.
const MAX_CONTEXT_TERMS: usize = 100;
/// Safe bound on each term; Apple Speech gets a clean, finite context list.
const MAX_CONTEXT_TERM_CHARS: usize = 120;

type SpeechResultCallback = extern "C" fn(
    context: *mut c_void,
    text: *const c_char,
    start_seconds: f64,
    duration_seconds: f64,
    is_final: i32,
);

unsafe extern "C" {
    fn ai_notetaker_speech_analyzer_status(
        language: *const c_char,
        installed_count_out: *mut u32,
        locale_installed_out: *mut bool,
    ) -> i32;

    fn ai_notetaker_speech_analyzer_install_asset(
        language: *const c_char,
        error_buffer: *mut c_char,
        error_buffer_len: i32,
    ) -> i32;

    fn ai_notetaker_speech_analyzer_stream_start(
        language: *const c_char,
        terms: *const *const c_char,
        term_count: i32,
        context: *mut c_void,
        on_result: Option<SpeechResultCallback>,
        error_buffer: *mut c_char,
        error_buffer_len: i32,
    ) -> *mut c_void;

    fn ai_notetaker_speech_analyzer_stream_push(
        handle: *mut c_void,
        samples: *const i16,
        sample_count: i32,
        error_buffer: *mut c_char,
        error_buffer_len: i32,
    ) -> i32;

    fn ai_notetaker_speech_analyzer_stream_finish(
        handle: *mut c_void,
        error_buffer: *mut c_char,
        error_buffer_len: i32,
    ) -> i32;

    fn ai_notetaker_speech_analyzer_stream_cancel(handle: *mut c_void);
}

/// Checks whether Apple Speech can transcribe for `language` on this Mac.
pub fn status(language: Option<&str>) -> AppleSpeechStatus {
    let c_language = language.and_then(|code| CString::new(code).ok());
    let language_ptr = c_language
        .as_ref()
        .map_or(std::ptr::null(), |code| code.as_ptr());
    let mut installed_locales: u32 = 0;
    let mut locale_installed = false;
    // SAFETY: The pointer is either null or a valid NUL-terminated string that outlives the call,
    // and both out-pointers are valid for the duration of the call.
    let code = unsafe {
        ai_notetaker_speech_analyzer_status(
            language_ptr,
            &mut installed_locales as *mut u32,
            &mut locale_installed as *mut bool,
        )
    };
    let (availability, message) = match code {
        STATUS_READY => (
            AppleSpeechAvailability::Ready,
            "Apple Speech is ready on this Mac.".to_owned(),
        ),
        STATUS_ASSET_REQUIRED => (
            AppleSpeechAvailability::AssetRequired,
            "Download the Apple Speech model for this language in Settings.".to_owned(),
        ),
        STATUS_REQUIRES_MACOS_26 => (
            AppleSpeechAvailability::RequiresMacos26,
            "Apple Speech requires macOS 26 or later.".to_owned(),
        ),
        STATUS_UNAVAILABLE => (
            AppleSpeechAvailability::Unavailable,
            "Apple Speech is not available for this language on this Mac.".to_owned(),
        ),
        _ => (
            AppleSpeechAvailability::Unavailable,
            "Apple Speech could not be checked on this Mac.".to_owned(),
        ),
    };
    AppleSpeechStatus {
        availability,
        message,
        installed_locales,
        locale_installed,
    }
}

fn error_message(buffer: &[c_char], fallback: &str) -> String {
    if buffer.first().copied().unwrap_or(0) == 0 {
        return fallback.to_owned();
    }
    // SAFETY: Swift always NUL-terminates the text inside `buffer`.
    let raw = unsafe { CStr::from_ptr(buffer.as_ptr()) };
    let text = raw.to_string_lossy().trim().to_owned();
    if text.is_empty() {
        fallback.to_owned()
    } else {
        text
    }
}

fn ensure_apple_speech_ready(language: Option<&str>) -> AppResult<()> {
    let status = status(language);
    match status.availability {
        AppleSpeechAvailability::Ready => Ok(()),
        AppleSpeechAvailability::AssetRequired => Err(AppError::ModelMissing(status.message)),
        AppleSpeechAvailability::RequiresMacos26 | AppleSpeechAvailability::Unavailable => {
            Err(AppError::LocalModel(status.message))
        }
    }
}

/// Downloads the Apple Speech model for `language`. Only called explicitly from Settings.
pub async fn install_asset(language: Option<&str>) -> AppResult<AppleSpeechStatus> {
    if language.is_some_and(|code| code.contains('\0')) {
        return Err(AppError::InvalidInput(
            "That transcription language is not supported.".into(),
        ));
    }
    let language_owned = language.map(str::to_owned);
    let installed = tokio::task::spawn_blocking(move || -> AppResult<()> {
        let c_language = language_owned
            .as_deref()
            .and_then(|code| CString::new(code).ok());
        let language_ptr = c_language
            .as_ref()
            .map_or(std::ptr::null(), |code| code.as_ptr());
        let mut error_buffer = [0 as c_char; ERROR_BUFFER_LEN];
        // SAFETY: The language pointer is null or a valid C string, and the error buffer is
        // writable for its full length during the call.
        let code = unsafe {
            ai_notetaker_speech_analyzer_install_asset(
                language_ptr,
                error_buffer.as_mut_ptr(),
                error_buffer.len() as i32,
            )
        };
        if code == STATUS_READY {
            Ok(())
        } else {
            let fallback = if code == STATUS_REQUIRES_MACOS_26 {
                "Apple Speech requires macOS 26 or later."
            } else {
                "Could not install the Apple Speech model."
            };
            Err(AppError::LocalModel(error_message(&error_buffer, fallback)))
        }
    })
    .await
    .map_err(|error| {
        AppError::LocalModel(format!("Apple Speech installation task stopped: {error}"))
    })?;
    installed?;
    Ok(status(language))
}

/// Keeps the glossary useful and bounded before handing terms to Apple's `AnalysisContext`.
fn prepare_context_terms(terms: &[String]) -> Vec<String> {
    let mut selected = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for raw in terms {
        let term = raw.trim();
        if term.is_empty() || term.chars().any(char::is_control) {
            continue;
        }
        if term.chars().count() > MAX_CONTEXT_TERM_CHARS {
            continue;
        }
        if !seen.insert(term.to_lowercase()) {
            continue;
        }
        selected.push(term.to_owned());
        if selected.len() >= MAX_CONTEXT_TERMS {
            break;
        }
    }
    selected
}

struct RawSpeechResult {
    text: String,
    start_seconds: f64,
    duration_seconds: f64,
    is_final: bool,
}

struct SpeechCallbackContext {
    sender: mpsc::Sender<RawSpeechResult>,
    overflow: Mutex<VecDeque<RawSpeechResult>>,
}

impl SpeechCallbackContext {
    fn new(sender: mpsc::Sender<RawSpeechResult>) -> Self {
        Self {
            sender,
            overflow: Mutex::new(VecDeque::new()),
        }
    }

    fn deliver(&self, result: RawSpeechResult) {
        if let Ok(mut queue) = self.overflow.lock()
            && !queue.is_empty()
        {
            if result.is_final {
                queue.push_back(result);
            }
            return;
        }
        match self.sender.try_send(result) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(result)) => {
                if result.is_final
                    && let Ok(mut queue) = self.overflow.lock()
                {
                    queue.push_back(result);
                }
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
    }

    fn take_overflow(&self) -> Vec<RawSpeechResult> {
        self.overflow
            .lock()
            .map(|mut queue| queue.drain(..).collect())
            .unwrap_or_default()
    }
}

extern "C" fn collect_speech_result(
    context: *mut c_void,
    text: *const c_char,
    start_seconds: f64,
    duration_seconds: f64,
    is_final: i32,
) {
    if context.is_null() || text.is_null() {
        return;
    }
    // SAFETY: Swift calls this only while the session handle is alive, and `cancel`
    // synchronizes with in-flight callbacks before the owning `Arc` is dropped.
    let context = unsafe { &*(context as *const SpeechCallbackContext) };
    // SAFETY: Swift passes a valid NUL-terminated UTF-8 string for the duration of the call.
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    context.deliver(RawSpeechResult {
        text: text.to_owned(),
        start_seconds,
        duration_seconds,
        is_final: is_final != 0,
    });
}

/// Owns one opaque Swift session token so cancellation may be requested from another thread.
/// Swift keeps the session alive for calls already in progress while removing the token.
struct SessionHandle {
    raw: Mutex<usize>,
}

impl SessionHandle {
    fn new(handle: *mut c_void) -> Self {
        Self {
            raw: Mutex::new(handle as usize),
        }
    }

    fn current(&self) -> Option<*mut c_void> {
        let raw = *self.raw.lock().unwrap_or_else(|error| error.into_inner());
        (raw != 0).then_some(raw as *mut c_void)
    }

    fn cancel(&self) {
        let raw = {
            let mut slot = self.raw.lock().unwrap_or_else(|error| error.into_inner());
            std::mem::replace(&mut *slot, 0)
        };
        if raw != 0 {
            // SAFETY: The token came from `stream_start` and is cancelled exactly once here.
            unsafe {
                ai_notetaker_speech_analyzer_stream_cancel(raw as *mut c_void);
            }
        }
    }
}

struct SwiftSpeechSession {
    handle: Arc<SessionHandle>,
    context: Arc<SpeechCallbackContext>,
}

// SAFETY: Swift serializes calls on the session and keeps an in-flight call alive if another
// thread cancels its token; the callback context is shared through `Arc`.
unsafe impl Send for SwiftSpeechSession {}

impl SwiftSpeechSession {
    fn start(
        language: Option<&str>,
        terms: &[String],
        context: Arc<SpeechCallbackContext>,
    ) -> AppResult<Self> {
        let c_language = language.map(CString::new).transpose().map_err(|_| {
            AppError::InvalidInput("That transcription language is not supported.".into())
        })?;
        let c_terms: Vec<CString> = terms
            .iter()
            .filter_map(|term| CString::new(term.as_str()).ok())
            .collect();
        let term_ptrs: Vec<*const c_char> = c_terms.iter().map(|term| term.as_ptr()).collect();
        let mut error_buffer = [0 as c_char; ERROR_BUFFER_LEN];
        let context_ptr = Arc::as_ptr(&context) as *mut c_void;
        // SAFETY: Every pointer is valid for the duration of the call, the callback context
        // outlives the handle through `self.context`, and the returned handle is owned here.
        let handle = unsafe {
            ai_notetaker_speech_analyzer_stream_start(
                c_language
                    .as_ref()
                    .map_or(std::ptr::null(), |code| code.as_ptr()),
                if term_ptrs.is_empty() {
                    std::ptr::null()
                } else {
                    term_ptrs.as_ptr()
                },
                i32::try_from(term_ptrs.len()).unwrap_or(i32::MAX),
                context_ptr,
                Some(collect_speech_result),
                error_buffer.as_mut_ptr(),
                error_buffer.len() as i32,
            )
        };
        if handle.is_null() {
            let message = error_message(&error_buffer, "Could not start Apple Speech on this Mac.");
            return Err(AppError::LocalModel(message));
        }
        Ok(Self {
            handle: Arc::new(SessionHandle::new(handle)),
            context,
        })
    }

    fn push(&mut self, samples: &[i16]) -> AppResult<()> {
        if samples.is_empty() {
            return Ok(());
        }
        let Some(handle) = self.handle.current() else {
            return Err(AppError::LocalModel(
                "Apple Speech session was cancelled.".into(),
            ));
        };
        let count = i32::try_from(samples.len()).map_err(|_| {
            AppError::LocalModel("The audio chunk is too large for Apple Speech.".into())
        })?;
        let mut error_buffer = [0 as c_char; ERROR_BUFFER_LEN];
        // SAFETY: The token was produced by `stream_start`; Swift keeps the session alive for
        // this call even if cancellation removes the token concurrently.
        let status = unsafe {
            ai_notetaker_speech_analyzer_stream_push(
                handle,
                samples.as_ptr(),
                count,
                error_buffer.as_mut_ptr(),
                error_buffer.len() as i32,
            )
        };
        if status == STATUS_READY {
            Ok(())
        } else {
            Err(AppError::LocalModel(error_message(
                &error_buffer,
                "Apple Speech could not process audio.",
            )))
        }
    }

    fn finish(self) -> AppResult<()> {
        let Some(handle) = self.handle.current() else {
            return Err(AppError::LocalModel(
                "Apple Speech session was cancelled.".into(),
            ));
        };
        let mut error_buffer = [0 as c_char; ERROR_BUFFER_LEN];
        // SAFETY: The token is live; Swift keeps the session alive during the call.
        let status = unsafe {
            ai_notetaker_speech_analyzer_stream_finish(
                handle,
                error_buffer.as_mut_ptr(),
                error_buffer.len() as i32,
            )
        };
        if status == STATUS_READY {
            Ok(())
        } else {
            Err(AppError::LocalModel(error_message(
                &error_buffer,
                "Apple Speech could not finish transcription.",
            )))
        }
    }
}

impl Drop for SwiftSpeechSession {
    fn drop(&mut self) {
        self.handle.cancel();
        let _ = &self.context;
    }
}

/// Cancels the shared session if the awaiting future is dropped before its blocking task ends.
struct CancelOnDrop {
    handle: Option<Arc<SessionHandle>>,
}

impl CancelOnDrop {
    fn new(handle: Arc<SessionHandle>) -> Self {
        Self {
            handle: Some(handle),
        }
    }

    fn disarm(&mut self) {
        self.handle = None;
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.cancel();
        }
    }
}

fn speaker_label(track: Track) -> &'static str {
    match track {
        Track::Me => "Me",
        Track::Others => "Others",
    }
}

fn segment_from_result(
    result: RawSpeechResult,
    clock: &StreamClock,
    track: Track,
) -> Option<SegmentDraft> {
    let text = result.text.trim();
    if text.is_empty() {
        return None;
    }
    let start_seconds = if result.start_seconds.is_finite() && result.start_seconds > 0.0 {
        result.start_seconds
    } else {
        0.0
    };
    let duration_seconds = if result.duration_seconds.is_finite() && result.duration_seconds > 0.0 {
        result.duration_seconds
    } else {
        0.0
    };
    let start_ms = clock.map_start_sec(start_seconds);
    let end_ms = clock
        .map_end_sec(start_seconds + duration_seconds)
        .max(start_ms);
    Some(SegmentDraft {
        track,
        speaker_label: speaker_label(track).to_owned(),
        start_ms,
        end_ms,
        text: text.to_owned(),
        is_final: result.is_final,
    })
}

async fn deliver_speech_result(
    raw: RawSpeechResult,
    clock: &StreamClock,
    track: Track,
    events: &mpsc::Sender<SttEvent>,
) -> bool {
    let Some(segment) = segment_from_result(raw, clock, track) else {
        return true;
    };
    events.send(SttEvent::Segment(segment)).await.is_ok()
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

/// Apple Speech through `SpeechAnalyzer`. Holds no network client.
#[derive(Debug, Default)]
pub struct AppleSpeechProvider;

impl SttProvider for AppleSpeechProvider {
    fn stream<'a>(
        &'a self,
        request: SttStreamRequest,
        frames: mpsc::Receiver<AudioFrame>,
        events: mpsc::Sender<SttEvent>,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(run_stream(request, frames, events))
    }

    fn transcribe_file<'a>(
        &'a self,
        request: SttBatchRequest,
    ) -> BoxFuture<'a, AppResult<Vec<SegmentDraft>>> {
        Box::pin(transcribe_file(request))
    }
}

async fn run_stream(
    request: SttStreamRequest,
    mut frames: mpsc::Receiver<AudioFrame>,
    events: mpsc::Sender<SttEvent>,
) -> AppResult<()> {
    ensure_apple_speech_ready(request.hints.language.as_deref())?;

    let track = request.track;
    if !emit_status(&events, track, SttConnection::Connecting, None).await {
        return Ok(());
    }

    let terms = prepare_context_terms(&request.hints.terms);
    let (bridge_tx, mut bridge_rx) = mpsc::channel::<RawSpeechResult>(STT_EVENT_CHANNEL_CAPACITY);
    let context = Arc::new(SpeechCallbackContext::new(bridge_tx));
    let mut session = SwiftSpeechSession::start(
        request.hints.language.as_deref(),
        &terms,
        Arc::clone(&context),
    )?;

    if !emit_status(&events, track, SttConnection::Live, None).await {
        return Ok(());
    }

    let mut clock = StreamClock::default();
    let mut bridge_open = true;

    loop {
        while let Ok(raw) = bridge_rx.try_recv() {
            if !deliver_speech_result(raw, &clock, track, &events).await {
                return Ok(());
            }
        }
        for raw in context.take_overflow() {
            if !deliver_speech_result(raw, &clock, track, &events).await {
                return Ok(());
            }
        }

        tokio::select! {
            maybe_frame = frames.recv() => {
                match maybe_frame {
                    Some(frame) => {
                        if frame.samples.is_empty() {
                            continue;
                        }
                        clock.record_frame(frame.start_ms, frame.samples.len());
                        session.push(&frame.samples)?;
                    }
                    None => break,
                }
            }
            maybe_result = bridge_rx.recv(), if bridge_open => {
                match maybe_result {
                    Some(raw) => {
                        if !deliver_speech_result(raw, &clock, track, &events).await {
                            return Ok(());
                        }
                    }
                    None => {
                        bridge_open = false;
                    }
                }
            }
        }
    }

    let mut finish_task = tokio::task::spawn_blocking(move || session.finish());
    let finish_result = loop {
        while let Ok(raw) = bridge_rx.try_recv() {
            if !deliver_speech_result(raw, &clock, track, &events).await {
                return Ok(());
            }
        }
        for raw in context.take_overflow() {
            if !deliver_speech_result(raw, &clock, track, &events).await {
                return Ok(());
            }
        }
        tokio::select! {
            maybe_result = bridge_rx.recv(), if bridge_open => {
                match maybe_result {
                    Some(raw) => {
                        if !deliver_speech_result(raw, &clock, track, &events).await {
                            return Ok(());
                        }
                    }
                    None => {
                        bridge_open = false;
                    }
                }
            }
            joined = &mut finish_task => break joined,
        }
    };

    while let Ok(raw) = bridge_rx.try_recv() {
        if !deliver_speech_result(raw, &clock, track, &events).await {
            return Ok(());
        }
    }
    for raw in context.take_overflow() {
        if !deliver_speech_result(raw, &clock, track, &events).await {
            return Ok(());
        }
    }

    match finish_result {
        Ok(result) => result?,
        Err(error) => {
            return Err(AppError::LocalModel(format!(
                "Apple Speech finish task stopped: {error}"
            )));
        }
    }

    let _ = emit_status(&events, track, SttConnection::Closed, None).await;
    Ok(())
}

/// Reads a fixed-length recording in consecutive windows, never requesting more than one window
/// at a time. `read` returns converted 16 kHz mono PCM from a start offset and length in ms.
struct WindowReader<F> {
    duration_ms: i64,
    window_ms: i64,
    cursor_ms: i64,
    read: F,
    done: bool,
}

impl<F> WindowReader<F>
where
    F: FnMut(i64, i64) -> AppResult<Vec<i16>>,
{
    fn new(duration_ms: i64, window_ms: i64, read: F) -> Self {
        Self {
            duration_ms: duration_ms.max(0),
            window_ms: window_ms.max(1),
            cursor_ms: 0,
            read,
            done: false,
        }
    }

    fn next_window(&mut self) -> AppResult<Option<(i64, Vec<i16>)>> {
        if self.done || self.cursor_ms >= self.duration_ms {
            return Ok(None);
        }
        let start_ms = self.cursor_ms;
        let request_ms = (self.duration_ms - self.cursor_ms).min(self.window_ms);
        let samples = (self.read)(start_ms, request_ms)?;
        if samples.is_empty() {
            self.done = true;
            return Ok(None);
        }
        // A short read only happens at the end of the recording.
        if samples.len() < ms_to_samples(request_ms) {
            self.done = true;
        } else {
            self.cursor_ms = self.cursor_ms.saturating_add(request_ms);
        }
        Ok(Some((start_ms, samples)))
    }
}

/// MeOthers with echo suppression, read window by window. The gate keeps its state across
/// windows, so its decisions match the whole-file pass and memory stays bounded by one window.
fn echo_gated_windows(
    mut me: RecordingReader,
    mut others: RecordingReader,
    duration_ms: i64,
    window_ms: i64,
) -> WindowReader<impl FnMut(i64, i64) -> AppResult<Vec<i16>>> {
    let mut gated = GatedRecording::new(move |from: usize, count: usize| {
        let start_ms = samples_to_ms(from);
        let len_ms = samples_to_ms(count);
        Ok((
            to_pcm(&me.read(start_ms, len_ms, Channel::Me)?),
            to_pcm(&others.read(start_ms, len_ms, Channel::Others)?),
        ))
    });
    WindowReader::new(duration_ms, window_ms, move |start_ms, len_ms| {
        gated.samples(ms_to_samples(start_ms), ms_to_samples(len_ms))
    })
}

async fn transcribe_file(request: SttBatchRequest) -> AppResult<Vec<SegmentDraft>> {
    ensure_apple_speech_ready(request.hints.language.as_deref())?;
    if !request.audio_path.exists() {
        return Err(AppError::NotFound(
            "The audio file to transcribe could not be found.".into(),
        ));
    }

    match request.layout {
        AudioLayout::Mixed => {
            let mut reader = RecordingReader::open(&request.audio_path)?;
            let duration_ms = reader.duration_ms();
            let windows =
                WindowReader::new(duration_ms, FILE_WINDOW_MS, move |start_ms, len_ms| {
                    Ok(to_pcm(&reader.read(start_ms, len_ms, Channel::Mix)?))
                });
            transcribe_windows(Track::Others, request.hints, windows).await
        }
        AudioLayout::MeOthers => {
            let mut me_reader = RecordingReader::open(&request.audio_path)?;
            let duration_ms = me_reader.duration_ms();
            let me_segments = if request.echo_suppression {
                let others_reader = RecordingReader::open(&request.audio_path)?;
                let windows =
                    echo_gated_windows(me_reader, others_reader, duration_ms, FILE_WINDOW_MS);
                transcribe_windows(Track::Me, request.hints.clone(), windows).await?
            } else {
                let windows =
                    WindowReader::new(duration_ms, FILE_WINDOW_MS, move |start_ms, len_ms| {
                        Ok(to_pcm(&me_reader.read(start_ms, len_ms, Channel::Me)?))
                    });
                transcribe_windows(Track::Me, request.hints.clone(), windows).await?
            };
            let mut others_reader = RecordingReader::open(&request.audio_path)?;
            let others_windows =
                WindowReader::new(duration_ms, FILE_WINDOW_MS, move |start_ms, len_ms| {
                    Ok(to_pcm(&others_reader.read(
                        start_ms,
                        len_ms,
                        Channel::Others,
                    )?))
                });
            let others_segments =
                transcribe_windows(Track::Others, request.hints, others_windows).await?;

            let mut segments = me_segments;
            segments.extend(others_segments);
            // Stable: at the same moment, the user's words come first.
            segments.sort_by_key(|segment| segment.start_ms);
            Ok(segments)
        }
    }
}

type SharedClock = Arc<Mutex<StreamClock>>;

fn lock_clock(clock: &SharedClock) -> std::sync::MutexGuard<'_, StreamClock> {
    clock.lock().unwrap_or_else(|error| error.into_inner())
}

fn push_window(
    session: &mut SwiftSpeechSession,
    clock: &SharedClock,
    start_ms: i64,
    samples: &[i16],
) -> AppResult<()> {
    for (index, chunk) in samples.chunks(PUSH_FRAME_SAMPLES).enumerate() {
        let offset_ms = i64::try_from(index.saturating_mul(PUSH_FRAME_SAMPLES) / SAMPLES_PER_MS)
            .unwrap_or(i64::MAX);
        lock_clock(clock).record_frame(start_ms.saturating_add(offset_ms), chunk.len());
        session.push(chunk)?;
    }
    Ok(())
}

fn collect_final_segments(
    bridge_rx: &mut mpsc::Receiver<RawSpeechResult>,
    context: &SpeechCallbackContext,
    clock: &SharedClock,
    track: Track,
    segments: &mut Vec<SegmentDraft>,
) {
    let mut results = Vec::new();
    while let Ok(raw) = bridge_rx.try_recv() {
        results.push(raw);
    }
    results.extend(context.take_overflow());
    if results.is_empty() {
        return;
    }
    let clock = lock_clock(clock);
    for raw in results {
        push_final_segment(raw, &clock, track, segments);
    }
}

fn push_final_segment(
    raw: RawSpeechResult,
    clock: &StreamClock,
    track: Track,
    segments: &mut Vec<SegmentDraft>,
) {
    if !raw.is_final {
        return;
    }
    if let Some(segment) = segment_from_result(raw, clock, track) {
        segments.push(segment);
    }
}

struct BatchState {
    session: SwiftSpeechSession,
    clock: SharedClock,
}

fn push_batch_window(state: &mut BatchState, start_ms: i64, samples: &[i16]) -> AppResult<()> {
    push_window(&mut state.session, &state.clock, start_ms, samples)
}

async fn read_first_window<F>(
    mut windows: WindowReader<F>,
) -> AppResult<(WindowReader<F>, Option<(i64, Vec<i16>)>)>
where
    F: FnMut(i64, i64) -> AppResult<Vec<i16>> + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let first = windows.next_window()?;
        Ok((windows, first))
    })
    .await
    .map_err(|error| AppError::LocalModel(format!("Apple Speech audio task stopped: {error}")))?
}

/// Reads and pushes one window per blocking task so a backpressured Swift push never blocks a
/// tokio worker. Dropping the future cancels the shared session, which wakes a blocked push.
async fn pump_windows_blocking<F, S, P, D>(
    mut windows: WindowReader<F>,
    mut state: S,
    mut initial: Option<(i64, Vec<i16>)>,
    push: P,
    cancel_handle: Option<Arc<SessionHandle>>,
    mut after_step: D,
) -> AppResult<(WindowReader<F>, S)>
where
    F: FnMut(i64, i64) -> AppResult<Vec<i16>> + Send + 'static,
    S: Send + 'static,
    P: Fn(&mut S, i64, &[i16]) -> AppResult<()> + Send + Sync + 'static,
    D: FnMut(&S),
{
    let push = Arc::new(push);
    loop {
        let step_windows = windows;
        let step_state = state;
        let step_push = Arc::clone(&push);
        let step_initial = initial.take();
        let mut guard = cancel_handle
            .as_ref()
            .map(|handle| CancelOnDrop::new(Arc::clone(handle)));
        let joined = {
            let task =
                tokio::task::spawn_blocking(move || -> AppResult<(WindowReader<F>, S, bool)> {
                    let mut windows = step_windows;
                    let mut state = step_state;
                    let window = match step_initial {
                        Some(window) => Some(window),
                        None => windows.next_window()?,
                    };
                    let Some((start_ms, samples)) = window else {
                        return Ok((windows, state, false));
                    };
                    step_push(&mut state, start_ms, &samples)?;
                    Ok((windows, state, true))
                });
            task.await
        };
        if let Some(guard) = guard.as_mut() {
            guard.disarm();
        }
        let joined = joined.map_err(|error| {
            AppError::LocalModel(format!("Apple Speech audio task stopped: {error}"))
        })?;
        let (next_windows, next_state, pushed) = joined?;
        windows = next_windows;
        state = next_state;
        after_step(&state);
        if !pushed {
            return Ok((windows, state));
        }
    }
}

/// Streams bounded windows of PCM into one Apple Speech session and returns the final segments.
/// Dropping this future cancels the shared session and wakes any blocked push.
async fn transcribe_windows<F>(
    track: Track,
    hints: SttHints,
    windows: WindowReader<F>,
) -> AppResult<Vec<SegmentDraft>>
where
    F: FnMut(i64, i64) -> AppResult<Vec<i16>> + Send + 'static,
{
    let (windows, first) = read_first_window(windows).await?;
    let Some(first) = first else {
        return Ok(Vec::new());
    };

    let terms = prepare_context_terms(&hints.terms);
    let (bridge_tx, mut bridge_rx) = mpsc::channel::<RawSpeechResult>(STT_EVENT_CHANNEL_CAPACITY);
    let context = Arc::new(SpeechCallbackContext::new(bridge_tx));
    let session =
        SwiftSpeechSession::start(hints.language.as_deref(), &terms, Arc::clone(&context))?;
    let cancel_handle = Arc::clone(&session.handle);
    let state = BatchState {
        session,
        clock: Arc::new(Mutex::new(StreamClock::default())),
    };
    let mut segments = Vec::new();
    let (_, state) = pump_windows_blocking(
        windows,
        state,
        Some(first),
        push_batch_window,
        Some(cancel_handle),
        |state| {
            collect_final_segments(&mut bridge_rx, &context, &state.clock, track, &mut segments);
        },
    )
    .await?;

    let BatchState { session, clock } = state;
    let mut finish_guard = CancelOnDrop::new(Arc::clone(&session.handle));
    let mut finish_task = tokio::task::spawn_blocking(move || session.finish());
    let mut bridge_open = true;
    let finish_result = loop {
        collect_final_segments(&mut bridge_rx, &context, &clock, track, &mut segments);
        tokio::select! {
            maybe_result = bridge_rx.recv(), if bridge_open => {
                match maybe_result {
                    Some(raw) => {
                        let clock = lock_clock(&clock);
                        push_final_segment(raw, &clock, track, &mut segments);
                    }
                    None => bridge_open = false,
                }
            }
            joined = &mut finish_task => break joined,
        }
    };
    finish_guard.disarm();
    collect_final_segments(&mut bridge_rx, &context, &clock, track, &mut segments);

    match finish_result {
        Ok(result) => result?,
        Err(error) => {
            return Err(AppError::LocalModel(format!(
                "Apple Speech finish task stopped: {error}"
            )));
        }
    }
    segments.sort_by_key(|segment| segment.start_ms);
    Ok(segments)
}

fn ms_to_samples(ms: i64) -> usize {
    if ms <= 0 {
        return 0;
    }
    usize::try_from(ms.saturating_mul(SAMPLES_PER_MS as i64)).unwrap_or(usize::MAX)
}

fn samples_to_ms(samples: usize) -> i64 {
    i64::try_from(samples / SAMPLES_PER_MS).unwrap_or(i64::MAX)
}

fn to_pcm(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|&sample| (sample * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{path::Path, process::Command, time::Duration};

    use super::*;

    fn host_major_version() -> Option<u32> {
        let output = Command::new("sw_vers")
            .arg("-productVersion")
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let version = String::from_utf8(output.stdout).ok()?;
        version
            .trim()
            .split('.')
            .next()
            .and_then(|major| major.parse::<u32>().ok())
    }

    fn write_test_wav(path: &Path, sample_rate: u32, channels: u16, samples: &[i16]) {
        let bytes_per_sample = 2_u32;
        let data_len = u32::try_from(samples.len() * 2).unwrap();
        let byte_rate = sample_rate * u32::from(channels) * bytes_per_sample;
        let block_align = channels * bytes_per_sample as u16;
        let mut out = Vec::with_capacity(44 + samples.len() * 2);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16_u32.to_le_bytes());
        out.extend_from_slice(&1_u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&16_u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for sample in samples {
            out.extend_from_slice(&sample.to_le_bytes());
        }
        std::fs::write(path, out).unwrap();
    }

    fn tone_samples(seconds: f64, frequency: f64, amplitude: f64) -> Vec<i16> {
        let rate = f64::from(STT_SAMPLE_RATE_HZ);
        let count = (rate * seconds) as usize;
        (0..count)
            .map(|index| {
                let phase = 2.0 * std::f64::consts::PI * frequency * index as f64 / rate;
                (amplitude * phase.sin() * 32_767.0) as i16
            })
            .collect()
    }

    #[test]
    fn status_reports_honest_availability() {
        let english = status(Some("en"));
        let current = status(None);
        for report in [&english, &current] {
            assert!(!report.message.is_empty());
            match report.availability {
                AppleSpeechAvailability::Ready => {
                    assert!(report.locale_installed || report.installed_locales > 0);
                }
                AppleSpeechAvailability::AssetRequired => {}
                AppleSpeechAvailability::RequiresMacos26 => {
                    assert_eq!(report.installed_locales, 0);
                }
                AppleSpeechAvailability::Unavailable => {}
            }
        }
        if host_major_version().is_some_and(|major| major >= 26) {
            assert!(matches!(
                english.availability,
                AppleSpeechAvailability::Ready | AppleSpeechAvailability::AssetRequired
            ));
            assert!(matches!(
                current.availability,
                AppleSpeechAvailability::Ready | AppleSpeechAvailability::AssetRequired
            ));
            assert!(english.installed_locales > 0);
            assert!(current.installed_locales > 0);
        }
    }

    #[tokio::test]
    #[ignore = "changes system speech asset reservations"]
    async fn installing_an_already_present_asset_reports_ready() {
        if status(Some("en")).availability != AppleSpeechAvailability::Ready {
            return;
        }
        let updated = tokio::time::timeout(Duration::from_secs(10), install_asset(Some("en")))
            .await
            .expect("install_asset timed out")
            .unwrap();
        assert_eq!(updated.availability, AppleSpeechAvailability::Ready);
        assert!(updated.locale_installed || updated.installed_locales > 0);
    }

    #[test]
    fn context_terms_are_trimmed_deduplicated_and_bounded() {
        let raw = vec![
            "  Acme  ".to_owned(),
            String::new(),
            "   ".to_owned(),
            "acme".to_owned(),
            "bad\0term".to_owned(),
            "line\nbreak".to_owned(),
            "Zed".to_owned(),
        ];
        assert_eq!(
            prepare_context_terms(&raw),
            vec!["Acme".to_owned(), "Zed".to_owned()]
        );

        let too_long = "a".repeat(MAX_CONTEXT_TERM_CHARS + 1);
        let mut input = vec![too_long];
        input.extend((0..MAX_CONTEXT_TERMS + 20).map(|index| format!("term-{index}")));
        let prepared = prepare_context_terms(&input);
        assert_eq!(prepared.len(), MAX_CONTEXT_TERMS);
        assert_eq!(prepared[0], "term-0");
        assert!(
            prepared
                .iter()
                .all(|term| term.chars().count() <= MAX_CONTEXT_TERM_CHARS)
        );

        let exact = "b".repeat(MAX_CONTEXT_TERM_CHARS);
        assert_eq!(
            prepare_context_terms(std::slice::from_ref(&exact)),
            vec![exact]
        );
    }

    #[test]
    fn maps_stream_timestamps_through_clock_across_silence_gaps() {
        let mut clock = StreamClock::default();
        clock.record_frame(0, 16_000);
        clock.record_frame(6_000, 16_000);

        let first = segment_from_result(
            RawSpeechResult {
                text: "  Hello  ".into(),
                start_seconds: 0.25,
                duration_seconds: 0.5,
                is_final: false,
            },
            &clock,
            Track::Me,
        )
        .unwrap();
        assert_eq!((first.start_ms, first.end_ms), (250, 750));
        assert_eq!(first.speaker_label, "Me");
        assert_eq!(first.track, Track::Me);
        assert_eq!(first.text, "Hello");
        assert!(!first.is_final);

        let second = segment_from_result(
            RawSpeechResult {
                text: "There".into(),
                start_seconds: 1.2,
                duration_seconds: 0.3,
                is_final: true,
            },
            &clock,
            Track::Others,
        )
        .unwrap();
        assert_eq!((second.start_ms, second.end_ms), (6_200, 6_500));
        assert_eq!(second.speaker_label, "Others");
        assert_eq!(second.track, Track::Others);
        assert!(second.is_final);

        assert!(
            segment_from_result(
                RawSpeechResult {
                    text: "   ".into(),
                    start_seconds: 0.5,
                    duration_seconds: 0.1,
                    is_final: true,
                },
                &clock,
                Track::Me,
            )
            .is_none()
        );
    }

    #[tokio::test]
    async fn stream_with_immediately_closed_empty_frames_finishes_cleanly() {
        let availability = status(Some("en")).availability;
        let (frames, frames_rx) = mpsc::channel(1);
        drop(frames);
        let (events_tx, mut events_rx) = mpsc::channel(32);
        let result = tokio::time::timeout(
            Duration::from_secs(30),
            AppleSpeechProvider.stream(
                SttStreamRequest {
                    api_key: None,
                    model: String::new(),
                    track: Track::Me,
                    diarize: false,
                    hints: SttHints {
                        language: Some("en".into()),
                        terms: vec!["Acme".into(), "Zed".into()],
                    },
                },
                frames_rx,
                events_tx,
            ),
        )
        .await
        .expect("stream timed out");

        let mut connections = Vec::new();
        let mut segments = Vec::new();
        while let Some(event) = events_rx.recv().await {
            match event {
                SttEvent::Status(status) => connections.push(status.connection),
                SttEvent::Segment(segment) => segments.push(segment),
            }
        }

        match availability {
            AppleSpeechAvailability::Ready => {
                result.expect("empty stream should complete");
                assert_eq!(
                    connections,
                    vec![
                        SttConnection::Connecting,
                        SttConnection::Live,
                        SttConnection::Closed
                    ]
                );
                assert!(segments.is_empty());
            }
            AppleSpeechAvailability::AssetRequired => {
                assert!(matches!(result, Err(AppError::ModelMissing(_))));
            }
            AppleSpeechAvailability::RequiresMacos26 | AppleSpeechAvailability::Unavailable => {
                assert!(matches!(result, Err(AppError::LocalModel(_))));
            }
        }
    }

    #[tokio::test]
    async fn transcribe_file_handles_tiny_synthetic_audio() {
        let availability = status(Some("en")).availability;
        let dir = tempfile::tempdir().unwrap();
        let provider = AppleSpeechProvider;
        let hints = || SttHints {
            language: Some("en".into()),
            terms: vec!["Acme".into(), "  Acme  ".into(), String::new()],
        };

        let mono_path = dir.path().join("tone.wav");
        write_test_wav(
            &mono_path,
            STT_SAMPLE_RATE_HZ,
            1,
            &tone_samples(0.5, 440.0, 0.2),
        );
        let mixed = tokio::time::timeout(
            Duration::from_secs(45),
            provider.transcribe_file(SttBatchRequest {
                api_key: None,
                model: String::new(),
                audio_path: mono_path,
                hints: hints(),
                layout: AudioLayout::Mixed,
                echo_suppression: false,
            }),
        )
        .await
        .expect("mixed transcribe_file timed out");

        match availability {
            AppleSpeechAvailability::Ready => {
                let segments = mixed.expect("mixed WAV should transcribe cleanly");
                assert!(segments.iter().all(|segment| {
                    segment.is_final
                        && segment.track == Track::Others
                        && segment.speaker_label == "Others"
                }));
                assert!(
                    segments
                        .windows(2)
                        .all(|window| window[0].start_ms <= window[1].start_ms)
                );
            }
            AppleSpeechAvailability::AssetRequired => {
                assert!(matches!(mixed, Err(AppError::ModelMissing(_))));
                return;
            }
            AppleSpeechAvailability::RequiresMacos26 | AppleSpeechAvailability::Unavailable => {
                assert!(matches!(mixed, Err(AppError::LocalModel(_))));
                return;
            }
        }

        let left = tone_samples(0.5, 440.0, 0.2);
        let right = tone_samples(0.5, 880.0, 0.15);
        let mut stereo = Vec::with_capacity(left.len() * 2);
        for (me, others) in left.iter().zip(&right) {
            stereo.push(*me);
            stereo.push(*others);
        }
        let stereo_path = dir.path().join("stereo.wav");
        write_test_wav(&stereo_path, STT_SAMPLE_RATE_HZ, 2, &stereo);
        let stereo_result = tokio::time::timeout(
            Duration::from_secs(60),
            provider.transcribe_file(SttBatchRequest {
                api_key: None,
                model: String::new(),
                audio_path: stereo_path,
                hints: hints(),
                layout: AudioLayout::MeOthers,
                echo_suppression: true,
            }),
        )
        .await
        .expect("stereo transcribe_file timed out")
        .expect("stereo WAV should transcribe cleanly");
        assert!(stereo_result.iter().all(|segment| {
            segment.is_final
                && match segment.track {
                    Track::Me => segment.speaker_label == "Me",
                    Track::Others => segment.speaker_label == "Others",
                }
        }));
        assert!(
            stereo_result
                .windows(2)
                .all(|window| window[0].start_ms <= window[1].start_ms)
        );
    }

    #[tokio::test]
    #[ignore = "requires macOS 26 and NOTETAKER_TEST_APPLE_SPEECH_WAV"]
    async fn live_apple_speech_transcribes_synthetic_speech_wav() {
        let status = status(Some("en"));
        assert_eq!(
            status.availability,
            AppleSpeechAvailability::Ready,
            "Apple Speech English model must already be installed: {}",
            status.message
        );
        let Some(path) =
            std::env::var_os("NOTETAKER_TEST_APPLE_SPEECH_WAV").map(std::path::PathBuf::from)
        else {
            panic!("set NOTETAKER_TEST_APPLE_SPEECH_WAV to a 16 kHz mono WAV file");
        };
        let provider = AppleSpeechProvider;
        let result = tokio::time::timeout(
            Duration::from_secs(60),
            provider.transcribe_file(SttBatchRequest {
                api_key: None,
                model: String::new(),
                audio_path: path,
                hints: SttHints {
                    language: Some("en".into()),
                    terms: vec!["Thursday".into()],
                },
                layout: AudioLayout::Mixed,
                echo_suppression: false,
            }),
        )
        .await;
        let segments = match result {
            Ok(Ok(segments)) => segments,
            Ok(Err(error)) => panic!("live Apple Speech transcription failed: {error}"),
            Err(_) => panic!("live Apple Speech transcription timed out"),
        };
        let transcript = segments
            .iter()
            .map(|segment| segment.text.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        eprintln!("live Apple Speech transcript: {transcript}");
        assert!(
            !transcript.trim().is_empty(),
            "expected a non-empty transcript"
        );
    }

    #[test]
    fn callback_channel_overflow_keeps_finals_and_drops_volatile_results() {
        let (tx, mut rx) = mpsc::channel(STT_EVENT_CHANNEL_CAPACITY);
        let context = SpeechCallbackContext::new(tx);
        let volatile = |index: usize| RawSpeechResult {
            text: format!("volatile-{index}"),
            start_seconds: 0.0,
            duration_seconds: 0.1,
            is_final: false,
        };
        for index in 0..STT_EVENT_CHANNEL_CAPACITY {
            context.deliver(volatile(index));
        }
        // The bounded channel is full. Volatile results are dropped; finals are kept apart.
        context.deliver(volatile(999));
        for index in 0..2 {
            context.deliver(RawSpeechResult {
                text: format!("final-{index}"),
                start_seconds: 1.0,
                duration_seconds: 0.5,
                is_final: true,
            });
        }
        context.deliver(volatile(1000));

        let mut channel_texts = Vec::new();
        while let Ok(raw) = rx.try_recv() {
            channel_texts.push(raw.text);
        }
        assert_eq!(channel_texts.len(), STT_EVENT_CHANNEL_CAPACITY);
        assert!(
            channel_texts
                .iter()
                .all(|text| text.starts_with("volatile-"))
        );
        assert!(!channel_texts.iter().any(|text| text == "volatile-999"));

        let overflow = context.take_overflow();
        assert_eq!(
            overflow
                .iter()
                .map(|raw| raw.text.as_str())
                .collect::<Vec<_>>(),
            vec!["final-0", "final-1"]
        );
        assert!(overflow.iter().all(|raw| raw.is_final));
        assert!(context.take_overflow().is_empty());

        // After the overflow is drained the channel works again.
        context.deliver(volatile(1));
        assert_eq!(rx.try_recv().unwrap().text, "volatile-1");

        // A closed receiver silently drops results instead of panicking.
        drop(rx);
        context.deliver(RawSpeechResult {
            text: "after-close".into(),
            start_seconds: 0.0,
            duration_seconds: 0.1,
            is_final: true,
        });
    }

    #[test]
    fn callback_handles_null_pointers_empty_text_and_closed_receiver() {
        let (tx, mut rx) = mpsc::channel(4);
        let context = Arc::new(SpeechCallbackContext::new(tx));
        let pointer = Arc::as_ptr(&context) as *mut c_void;
        let text = CString::new("  hello  ").unwrap();
        let blank = CString::new("   ").unwrap();
        // SAFETY: the pointers are either null or valid for the duration of the call, and
        // `context` stays alive until after every call.
        collect_speech_result(std::ptr::null_mut(), text.as_ptr(), 0.0, 1.0, 1);
        collect_speech_result(pointer, std::ptr::null(), 0.0, 1.0, 1);
        collect_speech_result(pointer, blank.as_ptr(), 0.0, 1.0, 1);
        assert!(rx.try_recv().is_err());

        // SAFETY: as above.
        collect_speech_result(pointer, text.as_ptr(), 1.25, 2.5, 0);
        let raw = rx.try_recv().unwrap();
        assert_eq!(raw.text, "hello");
        assert_eq!(raw.start_seconds, 1.25);
        assert_eq!(raw.duration_seconds, 2.5);
        assert!(!raw.is_final);

        let (closed_tx, closed_rx) = mpsc::channel(1);
        drop(closed_rx);
        let closed_context = Arc::new(SpeechCallbackContext::new(closed_tx));
        let closed_pointer = Arc::as_ptr(&closed_context) as *mut c_void;
        // SAFETY: `closed_context` is alive for the call.
        collect_speech_result(closed_pointer, text.as_ptr(), 0.0, 1.0, 1);
    }

    #[test]
    fn session_with_missing_handle_fails_honestly_and_drops_safely() {
        let (tx, _rx) = mpsc::channel(1);
        let context = Arc::new(SpeechCallbackContext::new(tx));
        let mut session = SwiftSpeechSession {
            handle: Arc::new(SessionHandle::new(std::ptr::null_mut())),
            context,
        };
        let push_error = session.push(&[0, 1, 2]);
        assert!(
            matches!(push_error, Err(AppError::LocalModel(_))),
            "{push_error:?}"
        );
        let finish_error = session.finish();
        assert!(
            matches!(finish_error, Err(AppError::LocalModel(_))),
            "{finish_error:?}"
        );
    }

    #[tokio::test]
    async fn rust_session_finish_then_drop_and_cancel_drop_are_clean() {
        let availability = status(Some("en")).availability;
        let (tx, mut rx) = mpsc::channel::<RawSpeechResult>(8);
        let context = Arc::new(SpeechCallbackContext::new(tx));
        match availability {
            AppleSpeechAvailability::Ready => {
                let session = SwiftSpeechSession::start(Some("en"), &[], Arc::clone(&context))
                    .expect("ready Apple Speech should start");
                // Empty-audio finish: finish consumes the session and its Drop cancels it once.
                session
                    .finish()
                    .expect("empty session should finish cleanly");
                let cancelled = SwiftSpeechSession::start(Some("en"), &[], Arc::clone(&context))
                    .expect("ready Apple Speech should start again");
                // Drop without finish cancels the Swift session.
                drop(cancelled);
                tokio::time::sleep(Duration::from_millis(100)).await;
                assert!(rx.try_recv().is_err(), "cancelled session emitted a result");
            }
            AppleSpeechAvailability::AssetRequired
            | AppleSpeechAvailability::RequiresMacos26
            | AppleSpeechAvailability::Unavailable => {
                let result = SwiftSpeechSession::start(Some("en"), &[], context);
                assert!(matches!(result, Err(AppError::LocalModel(_))));
            }
        }
    }

    #[test]
    fn availability_mapping_reports_honest_errors_never_fake_success() {
        for language in [None, Some("en"), Some("zz")] {
            let report = status(language);
            assert!(!report.message.trim().is_empty());
            let ready = ensure_apple_speech_ready(language);
            match report.availability {
                AppleSpeechAvailability::Ready => assert!(ready.is_ok()),
                AppleSpeechAvailability::AssetRequired => {
                    assert!(matches!(ready, Err(AppError::ModelMissing(_))));
                }
                AppleSpeechAvailability::RequiresMacos26 | AppleSpeechAvailability::Unavailable => {
                    assert!(matches!(ready, Err(AppError::LocalModel(_))));
                }
            }
        }
        let unsupported = status(Some("zz"));
        assert!(matches!(
            unsupported.availability,
            AppleSpeechAvailability::Unavailable | AppleSpeechAvailability::RequiresMacos26
        ));
        assert!(matches!(
            ensure_apple_speech_ready(Some("zz")),
            Err(AppError::LocalModel(_))
        ));
        if host_major_version().is_some_and(|major| major >= 26) {
            assert_eq!(
                unsupported.availability,
                AppleSpeechAvailability::Unavailable
            );
        }
    }

    #[tokio::test]
    async fn unsupported_language_stream_and_file_fail_without_fake_segments() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("empty.wav");
        write_test_wav(&wav, STT_SAMPLE_RATE_HZ, 1, &[]);
        let provider = AppleSpeechProvider;
        let hints = SttHints {
            language: Some("zz".into()),
            terms: Vec::new(),
        };
        let file_result = provider
            .transcribe_file(SttBatchRequest {
                api_key: None,
                model: String::new(),
                audio_path: wav,
                hints: hints.clone(),
                layout: AudioLayout::Mixed,
                echo_suppression: false,
            })
            .await;
        assert!(
            matches!(file_result, Err(AppError::LocalModel(_))),
            "{file_result:?}"
        );

        let (frames_tx, frames_rx) = mpsc::channel(1);
        drop(frames_tx);
        let (events_tx, _events_rx) = mpsc::channel(4);
        let stream_result = provider
            .stream(
                SttStreamRequest {
                    api_key: None,
                    model: String::new(),
                    track: Track::Me,
                    diarize: false,
                    hints,
                },
                frames_rx,
                events_tx,
            )
            .await;
        assert!(
            matches!(stream_result, Err(AppError::LocalModel(_))),
            "{stream_result:?}"
        );
    }

    #[test]
    fn window_reader_reads_bounded_windows_and_pushes_every_sample_in_order() {
        let total_ms = FILE_WINDOW_MS * 4 + 7_321;
        let mut requests = Vec::new();
        let mut windows = WindowReader::new(total_ms, FILE_WINDOW_MS, |start_ms, len_ms| {
            requests.push((start_ms, len_ms));
            let first = usize::try_from(start_ms).unwrap() * SAMPLES_PER_MS;
            let count = usize::try_from(len_ms).unwrap() * SAMPLES_PER_MS;
            Ok((0..count)
                .map(|offset| ((first + offset) % 32_768) as i16)
                .collect())
        });
        let mut pushed = 0_usize;
        let mut expected_start_ms = 0_i64;
        let mut window_count = 0_usize;
        // A fake push sink: every sample must arrive once, in order, through bounded windows.
        while let Some((start_ms, samples)) = windows.next_window().unwrap() {
            assert_eq!(start_ms, expected_start_ms);
            assert!(samples.len() <= ms_to_samples(FILE_WINDOW_MS));
            for (offset, &sample) in samples.iter().enumerate() {
                assert_eq!(sample, ((pushed + offset) % 32_768) as i16);
            }
            pushed += samples.len();
            expected_start_ms += samples_to_ms(samples.len());
            window_count += 1;
        }
        assert_eq!(window_count, 5);
        assert_eq!(pushed, ms_to_samples(total_ms));
        assert_eq!(requests.len(), 5);
        assert!(requests.iter().all(|&(_, len_ms)| len_ms <= FILE_WINDOW_MS));
        assert_eq!(requests[0], (0, FILE_WINDOW_MS));
        assert_eq!(
            requests.last().copied(),
            Some((FILE_WINDOW_MS * 4, total_ms - FILE_WINDOW_MS * 4))
        );
    }

    #[tokio::test]
    async fn blocking_push_holds_the_read_loop_in_step() {
        use std::sync::{
            Condvar,
            atomic::{AtomicUsize, Ordering},
        };

        use tokio::sync::oneshot;

        let reads = Arc::new(AtomicUsize::new(0));
        let read_counter = Arc::clone(&reads);
        let windows = WindowReader::new(5_000, 1_000, move |_start_ms, len_ms| {
            read_counter.fetch_add(1, Ordering::SeqCst);
            Ok(vec![7_i16; ms_to_samples(len_ms)])
        });
        let pushes = Arc::new(AtomicUsize::new(0));
        let push_counter = Arc::clone(&pushes);
        let (started_tx, started_rx) = oneshot::channel();
        let started = Arc::new(Mutex::new(Some(started_tx)));
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let push_gate = Arc::clone(&gate);
        let push = move |_state: &mut (), _start_ms: i64, _samples: &[i16]| -> AppResult<()> {
            let call = push_counter.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                if let Some(tx) = started.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                let (lock, ready) = &*push_gate;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = ready.wait(released).unwrap();
                }
            }
            Ok(())
        };

        let pump = tokio::spawn(pump_windows_blocking(
            windows,
            (),
            None,
            push,
            None,
            |_state: &()| {},
        ));
        started_rx.await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            reads.load(Ordering::SeqCst),
            1,
            "the loop must not read another window while push is blocked"
        );
        assert_eq!(pushes.load(Ordering::SeqCst), 1);

        {
            let (lock, ready) = &*gate;
            *lock.lock().unwrap() = true;
            ready.notify_all();
        }
        let (_, ()) = pump.await.unwrap().unwrap();
        assert_eq!(reads.load(Ordering::SeqCst), 5);
        assert_eq!(pushes.load(Ordering::SeqCst), 5);
    }

    #[test]
    fn windowed_echo_suppression_matches_the_whole_file_gate() {
        let rate = STT_SAMPLE_RATE_HZ as usize;
        let len = rate * 32 / 10;
        let bursts = |seed: u32, amplitude: f32| -> Vec<f32> {
            let mut state = seed;
            (0..len)
                .map(|index| {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    if index % 4_000 < 2_400 {
                        (state as f32 / u32::MAX as f32 * 2.0 - 1.0) * amplitude
                    } else {
                        0.0
                    }
                })
                .collect()
        };
        let others = bursts(7, 0.3);
        let lag = rate * 40 / 1_000;
        let mut me: Vec<f32> = (0..len)
            .map(|index| {
                index
                    .checked_sub(lag)
                    .map_or(0.0, |prior| others[prior] * 0.5)
            })
            .collect();
        let voice = bursts(11, 0.6);
        for index in 2 * rate..len {
            me[index] += voice[index];
        }
        let pcm = |samples: &[f32]| -> Vec<i16> {
            samples
                .iter()
                .map(|&sample| (sample * 32_767.0).round().clamp(-32_768.0, 32_767.0) as i16)
                .collect()
        };
        let raw_me = pcm(&me);
        let raw_others = pcm(&others);
        let mut stereo = Vec::with_capacity(len * 2);
        for (left, right) in raw_me.iter().zip(&raw_others) {
            stereo.push(*left);
            stereo.push(*right);
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gated.wav");
        write_test_wav(&path, STT_SAMPLE_RATE_HZ, 2, &stereo);

        let duration_ms = RecordingReader::open(&path).unwrap().duration_ms();
        let total_samples = ms_to_samples(duration_ms);
        let mut old_me = RecordingReader::open(&path).unwrap();
        let mut old_others = RecordingReader::open(&path).unwrap();
        let mut old_gate = GatedRecording::new(|from: usize, count: usize| {
            let start_ms = samples_to_ms(from);
            let len_ms = samples_to_ms(count);
            Ok((
                to_pcm(&old_me.read(start_ms, len_ms, Channel::Me)?),
                to_pcm(&old_others.read(start_ms, len_ms, Channel::Others)?),
            ))
        });
        let whole_file = old_gate.samples(0, total_samples).unwrap();

        let mut windows = echo_gated_windows(
            RecordingReader::open(&path).unwrap(),
            RecordingReader::open(&path).unwrap(),
            duration_ms,
            500,
        );
        let mut windowed = Vec::new();
        let mut window_count = 0_usize;
        while let Some((start_ms, samples)) = windows.next_window().unwrap() {
            assert_eq!(start_ms, samples_to_ms(windowed.len()));
            assert!(samples.len() <= ms_to_samples(500));
            windowed.extend_from_slice(&samples);
            window_count += 1;
        }
        assert!(window_count > 5, "the fixture must cross window edges");
        assert_eq!(windowed, whole_file);
        assert_eq!(windowed.len(), total_samples);
        // The gate really ran; this would pass trivially if the bleed were untouched.
        assert_ne!(windowed, raw_me);
    }

    #[tokio::test]
    async fn transcribe_windows_empty_audio_has_no_fake_segments() {
        let windows = WindowReader::new(0, FILE_WINDOW_MS, |_, _| Ok(Vec::new()));
        let segments = transcribe_windows(Track::Me, SttHints::default(), windows)
            .await
            .expect("empty PCM has nothing to recognize");
        assert!(segments.is_empty());

        let empty_read = WindowReader::new(FILE_WINDOW_MS, FILE_WINDOW_MS, |_, _| Ok(Vec::new()));
        let segments = transcribe_windows(Track::Me, SttHints::default(), empty_read)
            .await
            .expect("an empty read has nothing to recognize");
        assert!(segments.is_empty());
    }

    fn test_app_state(root: &Path) -> crate::commands::AppState {
        use std::sync::{Arc, atomic::AtomicBool};

        use tokio::sync::Mutex;

        use crate::{
            agenda::Agenda,
            helper::{HelperKind, ModelHelper},
            storage::Store,
            stt::models::ModelStore,
        };

        let audio_dir = root.join("audio");
        std::fs::create_dir_all(&audio_dir).unwrap();
        let store = Arc::new(Store::open(&root.join("db.sqlite3"), &audio_dir).unwrap());
        crate::commands::AppState {
            store,
            audio_dir,
            session: Mutex::new(None),
            models: Arc::new(ModelStore::new(root.join("models"))),
            whisper: Arc::new(ModelHelper::new(HelperKind::Whisper)),
            voice: Arc::new(ModelHelper::new(HelperKind::Voice)),
            agenda: Agenda::default(),
            insights: Mutex::new(()),
            echo_suppression: Arc::new(AtomicBool::new(false)),
            retranscribing: Mutex::new(None),
        }
    }

    #[test]
    fn local_only_settings_choose_the_requested_local_engine_and_never_cloud() {
        use crate::contracts::{LocalSttEngine, PrivacyMode, Settings};

        let root = tempfile::tempdir().unwrap();
        let state = test_app_state(root.path());
        let mut settings = Settings::default();
        assert_eq!(settings.local_stt_engine, LocalSttEngine::Whisper);

        settings.privacy_mode = PrivacyMode::LocalOnly;
        settings.local_stt_engine = LocalSttEngine::AppleSpeech;
        settings.stt_language = Some("en".into());
        let engine = crate::session::SttEngine::from_settings(&settings, &state);
        match engine {
            crate::session::SttEngine::AppleSpeech { language } => {
                assert_eq!(language.as_deref(), Some("en"));
            }
            _ => panic!("Local-Only Apple Speech settings must not open cloud STT"),
        }

        settings.local_stt_engine = LocalSttEngine::Whisper;
        let engine = crate::session::SttEngine::from_settings(&settings, &state);
        match engine {
            crate::session::SttEngine::Local { model_path, .. } => {
                assert!(
                    model_path.is_none(),
                    "an uninstalled Whisper model must fail, not fall back to cloud STT"
                );
            }
            _ => panic!("Local-Only Whisper settings must not open cloud STT"),
        }

        settings.privacy_mode = PrivacyMode::CloudFast;
        settings.local_stt_engine = LocalSttEngine::AppleSpeech;
        settings.stt_model = "nova-3".into();
        let engine = crate::session::SttEngine::from_settings(&settings, &state);
        match engine {
            crate::session::SttEngine::Cloud { model } => assert_eq!(model, "nova-3"),
            _ => panic!("Cloud Fast settings must use the cloud model"),
        }

        let apple = crate::session::SttEngine::AppleSpeech {
            language: Some("zz".into()),
        };
        match apple.open() {
            Ok(_) => panic!("unsupported Apple Speech must not report a provider"),
            Err(AppError::LocalModel(message)) => assert!(!message.trim().is_empty()),
            Err(other) => panic!("unsupported Apple Speech gave the wrong error: {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn status_blocking_helper_works_inside_a_multi_thread_runtime() {
        let report = crate::stt::apple_speech_status_blocking(Some("en"));
        assert!(!report.message.trim().is_empty());
    }
}
