//! Deepgram streaming (WebSocket) and batch file (HTTP) STT provider.

use std::path::Path;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HeaderValue};
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Error as WsError, Message, client::IntoClientRequest},
};

use crate::contracts::{
    ApiKey, AppError, AppResult, AudioFrame, AudioLayout, BoxFuture, STT_SAMPLE_RATE_HZ,
    SegmentDraft, SttBatchRequest, SttConnection, SttEvent, SttHints, SttProvider, SttStatusEvent,
    SttStreamRequest, Track,
};

use super::{
    clock::StreamClock,
    glossary::{encode_query_value, keyterm_query},
};

const DEEPGRAM_WS_URL: &str = "wss://api.deepgram.com/v1/listen";
const DEEPGRAM_HTTP_URL: &str = "https://api.deepgram.com/v1/listen";
const DEFAULT_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(4);
const DEFAULT_CLOSE_FLUSH_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_INITIAL_BACKOFF: Duration = Duration::from_millis(500);
const DEFAULT_MAX_BACKOFF: Duration = Duration::from_secs(16);
const KEEPALIVE_PAYLOAD: &str = r#"{"type":"KeepAlive"}"#;
const CLOSE_STREAM_PAYLOAD: &str = r#"{"type":"CloseStream"}"#;

#[derive(Debug, Clone)]
pub(crate) struct DeepgramConfig {
    pub ws_url: String,
    pub http_url: String,
    pub keepalive_interval: Duration,
    pub close_flush_timeout: Duration,
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
}

impl Default for DeepgramConfig {
    fn default() -> Self {
        Self {
            ws_url: DEEPGRAM_WS_URL.to_owned(),
            http_url: DEEPGRAM_HTTP_URL.to_owned(),
            keepalive_interval: DEFAULT_KEEPALIVE_INTERVAL,
            close_flush_timeout: DEFAULT_CLOSE_FLUSH_TIMEOUT,
            initial_backoff: DEFAULT_INITIAL_BACKOFF,
            max_backoff: DEFAULT_MAX_BACKOFF,
        }
    }
}

pub(crate) struct DeepgramProvider {
    config: DeepgramConfig,
    http: reqwest::Client,
}

impl DeepgramProvider {
    pub(crate) fn new() -> AppResult<Self> {
        Self::with_config(DeepgramConfig::default())
    }

    pub(crate) fn with_config(config: DeepgramConfig) -> AppResult<Self> {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let http = crate::privacy::http_client()
            .build()
            .map_err(|e| AppError::Network(format!("Could not initialize HTTP client: {e}")))?;
        Ok(Self { config, http })
    }
}

impl SttProvider for DeepgramProvider {
    fn stream<'a>(
        &'a self,
        request: SttStreamRequest,
        frames: mpsc::Receiver<AudioFrame>,
        events: mpsc::Sender<SttEvent>,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(run_stream(&self.config, request, frames, events))
    }

    fn transcribe_file<'a>(
        &'a self,
        request: SttBatchRequest,
    ) -> BoxFuture<'a, AppResult<Vec<SegmentDraft>>> {
        Box::pin(run_batch(&self.http, &self.config.http_url, request))
    }
}

// ------------------------------------------------------------------ URL/auth

/// `language` is checked: see [`super::check_language`].
fn build_live_url(base: &str, model: &str, diarize: bool, hints: &SttHints) -> String {
    let sep = if base.contains('?') { '&' } else { '?' };
    let mut url = format!(
        "{base}{sep}model={}&encoding=linear16&sample_rate={STT_SAMPLE_RATE_HZ}&channels=1&interim_results=true&smart_format=true&endpointing=300",
        encode_query_value(model)
    );
    if diarize {
        url.push_str("&diarize_model=latest");
    }
    // Without a language Deepgram assumes English; `multi` follows the speakers. Its live
    // stream has no language detection.
    url.push_str("&language=");
    url.push_str(hints.language.as_deref().unwrap_or("multi"));
    url.push_str(&keyterm_query(model, &hints.terms));
    url
}

/// `language` is checked: see [`super::check_language`].
fn build_batch_url(base: &str, model: &str, hints: &SttHints, layout: AudioLayout) -> String {
    let sep = if base.contains('?') { '&' } else { '?' };
    let language = match hints.language.as_deref() {
        Some(code) => format!("&language={code}"),
        None => "&detect_language=true".to_owned(),
    };
    let multichannel = match layout {
        AudioLayout::MeOthers => "&multichannel=true",
        AudioLayout::Mixed => "",
    };
    format!(
        "{base}{sep}model={}&smart_format=true&utterances=true&diarize_model=latest{multichannel}{language}{}",
        encode_query_value(model),
        keyterm_query(model, &hints.terms)
    )
}

fn auth_header_value(api_key: Option<&ApiKey>) -> AppResult<HeaderValue> {
    let api_key = api_key.ok_or_else(|| {
        AppError::MissingApiKey("Add a Deepgram API key in Settings to transcribe.".into())
    })?;
    let raw = format!("Token {}", api_key.expose());
    HeaderValue::from_str(&raw).map_err(|_| {
        AppError::InvalidInput(
            "The Deepgram API key contains invalid characters. Re-enter it in Settings.".into(),
        )
    })
}

fn map_http_status(status: u16, context: &str) -> (AppError, bool) {
    match status {
        401 | 403 => (
            AppError::Transcription(format!(
                "Deepgram rejected the API key (HTTP {status}). Check or replace your Deepgram key in Settings."
            )),
            false,
        ),
        400 => (
            AppError::Transcription(format!(
                "Deepgram rejected the {context} request (HTTP 400). Check the Deepgram model in Settings and try again."
            )),
            false,
        ),
        408 | 429 => (
            AppError::Network(format!(
                "Deepgram temporarily throttled or timed out the {context} request (HTTP {status}). Wait a moment and try again."
            )),
            true,
        ),
        500..=599 => (
            AppError::Network(format!(
                "Deepgram service error during {context} (HTTP {status}). Try again shortly."
            )),
            true,
        ),
        _ => (
            AppError::Transcription(format!(
                "Deepgram rejected the {context} request (HTTP {status}). Check your Settings and try again."
            )),
            false,
        ),
    }
}

fn backoff_delay(initial: Duration, max: Duration, attempt: u32) -> Duration {
    let exp = 1u32.checked_shl(attempt.min(16)).unwrap_or(u32::MAX);
    let capped = initial.saturating_mul(exp).min(max);
    // Jitter in [0.5, 1.0] of the capped backoff without pulling in a rand crate.
    let seed = u32::from_le_bytes({
        let bytes = uuid::Uuid::new_v4().into_bytes();
        [bytes[0], bytes[1], bytes[2], bytes[3]]
    });
    let factor = 0.5 + (seed as f64 / u32::MAX as f64) * 0.5;
    Duration::from_secs_f64((capped.as_secs_f64() * factor).max(0.0))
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

// ------------------------------------------------------------------ live WS

enum SessionOutcome {
    /// Input channel closed and flush completed (or timed out).
    Finished,
    /// Event receiver dropped; stop quietly.
    ReceiverClosed,
    /// Connection failed or dropped; caller should reconnect with backoff.
    Reconnect(String),
}

async fn run_stream(
    config: &DeepgramConfig,
    request: SttStreamRequest,
    mut frames: mpsc::Receiver<AudioFrame>,
    events: mpsc::Sender<SttEvent>,
) -> AppResult<()> {
    let auth = auth_header_value(request.api_key.as_ref())?;
    super::check_language(request.hints.language.as_deref())?;
    let url = build_live_url(
        &config.ws_url,
        &request.model,
        request.diarize,
        &request.hints,
    );
    let mut clock = StreamClock::default();
    let mut attempt: u32 = 0;

    if !emit_status(&events, request.track, SttConnection::Connecting, None).await {
        return Ok(());
    }

    loop {
        let mut ws_req = url
            .as_str()
            .into_client_request()
            .map_err(|_| AppError::InvalidInput("The Deepgram WebSocket URL is invalid.".into()))?;
        ws_req.headers_mut().insert(AUTHORIZATION, auth.clone());

        let ws_stream = match connect_async(ws_req).await {
            Ok((stream, _)) => stream,
            Err(WsError::Http(resp)) => {
                let status = resp.status().as_u16();
                let (err, retryable) = map_http_status(status, "live transcription");
                if !retryable {
                    return Err(err);
                }
                if !wait_for_reconnect(
                    config,
                    request.track,
                    &mut frames,
                    &events,
                    &mut attempt,
                    err.to_string(),
                )
                .await
                {
                    let _ = emit_status(&events, request.track, SttConnection::Closed, None).await;
                    return Ok(());
                }
                continue;
            }
            Err(WsError::Url(_)) | Err(WsError::HttpFormat(_)) => {
                return Err(AppError::InvalidInput(
                    "Could not form the Deepgram WebSocket request. Check your settings.".into(),
                ));
            }
            Err(error) => {
                let msg = format!(
                    "Could not reach Deepgram ({error}). Check your internet connection; retrying."
                );
                if !wait_for_reconnect(
                    config,
                    request.track,
                    &mut frames,
                    &events,
                    &mut attempt,
                    msg,
                )
                .await
                {
                    let _ = emit_status(&events, request.track, SttConnection::Closed, None).await;
                    return Ok(());
                }
                continue;
            }
        };

        // Each fresh socket restarts Deepgram's stream clock at zero.
        clock.reset();
        attempt = 0;
        if !emit_status(&events, request.track, SttConnection::Live, None).await {
            return Ok(());
        }

        match run_connected_session(
            ws_stream,
            config,
            request.track,
            request.diarize,
            &mut clock,
            &mut frames,
            &events,
        )
        .await
        {
            SessionOutcome::Finished => {
                let _ = emit_status(&events, request.track, SttConnection::Closed, None).await;
                return Ok(());
            }
            SessionOutcome::ReceiverClosed => return Ok(()),
            SessionOutcome::Reconnect(reason) => {
                if !wait_for_reconnect(
                    config,
                    request.track,
                    &mut frames,
                    &events,
                    &mut attempt,
                    reason,
                )
                .await
                {
                    let _ = emit_status(&events, request.track, SttConnection::Closed, None).await;
                    return Ok(());
                }
            }
        }
    }
}

async fn wait_for_reconnect(
    config: &DeepgramConfig,
    track: Track,
    frames: &mut mpsc::Receiver<AudioFrame>,
    events: &mpsc::Sender<SttEvent>,
    attempt: &mut u32,
    message: String,
) -> bool {
    if !emit_status(events, track, SttConnection::Reconnecting, Some(message)).await {
        return false;
    }
    let delay = backoff_delay(config.initial_backoff, config.max_backoff, *attempt);
    *attempt = attempt.saturating_add(1);
    let sleep = tokio::time::sleep(delay);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            () = &mut sleep => return true,
            frame = frames.recv() => {
                if frame.is_none() {
                    return false;
                }
                // Drop stale frames queued during downtime so reconnect resumes near live.
            }
        }
    }
}

async fn run_connected_session<S>(
    ws_stream: tokio_tungstenite::WebSocketStream<S>,
    config: &DeepgramConfig,
    track: Track,
    diarize: bool,
    clock: &mut StreamClock,
    frames: &mut mpsc::Receiver<AudioFrame>,
    events: &mpsc::Sender<SttEvent>,
) -> SessionOutcome
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let keepalive = tokio::time::sleep(config.keepalive_interval);
    let close_deadline = tokio::time::sleep(config.close_flush_timeout);
    tokio::pin!(keepalive, close_deadline);
    let mut input_closed = false;

    loop {
        tokio::select! {
            incoming = ws_rx.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let segments = parse_live_message(text.as_str(), track, diarize, clock);
                        for seg in segments {
                            if events.send(SttEvent::Segment(seg)).await.is_err() {
                                return SessionOutcome::ReceiverClosed;
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        return if input_closed {
                            SessionOutcome::Finished
                        } else {
                            SessionOutcome::Reconnect(
                                "Deepgram connection closed unexpectedly. Reconnecting.".into(),
                            )
                        };
                    }
                    Some(Ok(Message::Ping(_))) => {
                        // Drive tungstenite's queued Pong frame out promptly.
                        if ws_tx.flush().await.is_err() {
                            return if input_closed {
                                SessionOutcome::Finished
                            } else {
                                SessionOutcome::Reconnect(
                                    "Deepgram connection lost. Reconnecting.".into(),
                                )
                            };
                        }
                    }
                    Some(Ok(_)) => {}
                    Some(Err(error)) => {
                        return if input_closed {
                            SessionOutcome::Finished
                        } else {
                            SessionOutcome::Reconnect(format!(
                                "Deepgram connection interrupted ({error}). Reconnecting."
                            ))
                        };
                    }
                }
            }
            maybe_frame = frames.recv(), if !input_closed => {
                match maybe_frame {
                    Some(frame) => {
                        if frame.samples.is_empty() {
                            continue;
                        }
                        let payload = encode_pcm_le(&frame.samples);
                        if let Err(error) = ws_tx.send(Message::Binary(payload.into())).await {
                            return SessionOutcome::Reconnect(format!(
                                "Failed to send audio to Deepgram ({error}). Reconnecting."
                            ));
                        }
                        clock.record_frame(frame.start_ms, frame.samples.len());
                        keepalive.as_mut().reset(Instant::now() + config.keepalive_interval);
                    }
                    None => {
                        input_closed = true;
                        let _ = ws_tx.send(Message::Text(CLOSE_STREAM_PAYLOAD.into())).await;
                        close_deadline.as_mut().reset(Instant::now() + config.close_flush_timeout);
                    }
                }
            }
            () = &mut keepalive, if !input_closed => {
                if let Err(error) = ws_tx.send(Message::Text(KEEPALIVE_PAYLOAD.into())).await {
                    return SessionOutcome::Reconnect(format!(
                        "Deepgram keepalive failed ({error}). Reconnecting."
                    ));
                }
                keepalive.as_mut().reset(Instant::now() + config.keepalive_interval);
            }
            () = &mut close_deadline, if input_closed => {
                let _ = ws_tx.close().await;
                return SessionOutcome::Finished;
            }
        }
    }
}

fn encode_pcm_le(samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

// ------------------------------------------------------------------ parsing

#[derive(Debug, Deserialize)]
struct LiveMessage {
    #[serde(rename = "type")]
    msg_type: Option<String>,
    #[serde(default)]
    is_final: bool,
    #[serde(default)]
    start: f64,
    #[serde(default)]
    duration: f64,
    channel: Option<LiveChannel>,
}

#[derive(Debug, Deserialize)]
struct LiveChannel {
    #[serde(default)]
    alternatives: Vec<LiveAlternative>,
}

#[derive(Debug, Deserialize)]
struct LiveAlternative {
    #[serde(default)]
    transcript: String,
    #[serde(default)]
    words: Vec<LiveWord>,
}

#[derive(Debug, Deserialize)]
struct LiveWord {
    #[serde(default)]
    word: String,
    punctuated_word: Option<String>,
    #[serde(default)]
    start: f64,
    #[serde(default)]
    end: f64,
    speaker: Option<u32>,
}

fn speaker_label(track: Track, diarize: bool, speaker: Option<u32>) -> String {
    match track {
        Track::Me => "Me".to_owned(),
        Track::Others if diarize => match speaker {
            Some(index) => format!("Speaker {}", index.saturating_add(1)),
            None => "Others".to_owned(),
        },
        Track::Others => "Others".to_owned(),
    }
}

fn word_text(word: &LiveWord) -> &str {
    word.punctuated_word
        .as_deref()
        .filter(|text| !text.is_empty())
        .unwrap_or(&word.word)
}

fn parse_live_message(
    raw: &str,
    track: Track,
    diarize: bool,
    clock: &mut StreamClock,
) -> Vec<SegmentDraft> {
    let Ok(message) = serde_json::from_str::<LiveMessage>(raw) else {
        return Vec::new();
    };
    if let Some(msg_type) = message.msg_type.as_deref()
        && msg_type != "Results"
    {
        return Vec::new();
    }
    let Some(alt) = message
        .channel
        .and_then(|c| c.alternatives.into_iter().next())
    else {
        return Vec::new();
    };
    if alt.transcript.trim().is_empty() {
        if message.is_final {
            let cutoff = alt
                .words
                .last()
                .map(|w| w.end)
                .unwrap_or(message.start + message.duration);
            clock.prune_before_sec(cutoff);
        }
        return Vec::new();
    }

    if !message.is_final {
        let (start_sec, end_sec) = match (alt.words.first(), alt.words.last()) {
            (Some(first), Some(last)) => (first.start, last.end),
            _ => (message.start, message.start + message.duration),
        };
        let start_ms = clock.map_start_sec(start_sec);
        let end_ms = clock.map_end_sec(end_sec).max(start_ms);
        let speaker = alt.words.first().and_then(|w| w.speaker);
        return vec![SegmentDraft {
            track,
            speaker_label: speaker_label(track, diarize, speaker),
            start_ms,
            end_ms,
            text: alt.transcript.trim().to_owned(),
            is_final: false,
        }];
    }

    let cutoff = alt
        .words
        .last()
        .map(|w| w.end)
        .unwrap_or(message.start + message.duration);

    let segments = if alt.words.is_empty() {
        let start_ms = clock.map_start_sec(message.start);
        let end_ms = clock
            .map_end_sec(message.start + message.duration)
            .max(start_ms);
        vec![SegmentDraft {
            track,
            speaker_label: speaker_label(track, diarize, None),
            start_ms,
            end_ms,
            text: alt.transcript.trim().to_owned(),
            is_final: true,
        }]
    } else if track == Track::Others && diarize {
        split_words_by_speaker(&alt.words, track, true, clock)
    } else {
        let text = alt
            .words
            .iter()
            .map(word_text)
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let text = if text.trim().is_empty() {
            alt.transcript.trim().to_owned()
        } else {
            text
        };
        if text.is_empty() {
            Vec::new()
        } else {
            let start_ms = clock.map_start_sec(alt.words[0].start);
            let end_ms = clock
                .map_end_sec(alt.words[alt.words.len() - 1].end)
                .max(start_ms);
            vec![SegmentDraft {
                track,
                speaker_label: speaker_label(track, false, None),
                start_ms,
                end_ms,
                text,
                is_final: true,
            }]
        }
    };

    clock.prune_before_sec(cutoff);
    segments
}

fn split_words_by_speaker(
    words: &[LiveWord],
    track: Track,
    diarize: bool,
    clock: &StreamClock,
) -> Vec<SegmentDraft> {
    let mut out = Vec::new();
    let mut idx = 0;
    while idx < words.len() {
        let current_speaker = words[idx].speaker;
        let run_start = idx;
        while idx < words.len() && words[idx].speaker == current_speaker {
            idx += 1;
        }
        let run = &words[run_start..idx];
        let text = run
            .iter()
            .map(word_text)
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if text.trim().is_empty() {
            continue;
        }
        let start_ms = clock.map_start_sec(run[0].start);
        let end_ms = clock.map_end_sec(run[run.len() - 1].end).max(start_ms);
        out.push(SegmentDraft {
            track,
            speaker_label: speaker_label(track, diarize, current_speaker),
            start_ms,
            end_ms,
            text,
            is_final: true,
        });
    }
    out
}

// ------------------------------------------------------------------ batch

#[derive(Debug, Deserialize)]
struct BatchResponse {
    #[serde(default)]
    results: BatchResults,
}

#[derive(Debug, Default, Deserialize)]
struct BatchResults {
    #[serde(default)]
    utterances: Vec<BatchUtterance>,
}

#[derive(Debug, Deserialize)]
struct BatchUtterance {
    #[serde(default)]
    start: f64,
    #[serde(default)]
    end: f64,
    #[serde(default)]
    transcript: String,
    speaker: Option<u32>,
    channel: Option<u32>,
}

fn content_type_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("m4a" | "mp4") => "audio/mp4",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        _ => "application/octet-stream",
    }
}

async fn run_batch(
    http: &reqwest::Client,
    http_url: &str,
    request: SttBatchRequest,
) -> AppResult<Vec<SegmentDraft>> {
    let auth = auth_header_value(request.api_key.as_ref())?;
    super::check_language(request.hints.language.as_deref())?;
    let file = tokio::fs::File::open(&request.audio_path)
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => {
                AppError::NotFound("The audio file to transcribe could not be found.".into())
            }
            _ => AppError::InvalidInput(format!(
                "Could not open the audio file for transcription: {error}"
            )),
        })?;
    let content_length = file.metadata().await.ok().map(|meta| meta.len());
    let url = build_batch_url(http_url, &request.model, &request.hints, request.layout);

    let mut builder = http
        .post(&url)
        .header(AUTHORIZATION, auth)
        .header(CONTENT_TYPE, content_type_for_path(&request.audio_path))
        .body(reqwest::Body::from(file));
    if let Some(len) = content_length {
        builder = builder.header(CONTENT_LENGTH, len);
    }

    let response = builder.send().await.map_err(|error| {
        AppError::Network(format!(
            "Could not upload audio to Deepgram ({error}). Check your internet connection and try again."
        ))
    })?;

    let status = response.status().as_u16();
    if !response.status().is_success() {
        let (err, _) = map_http_status(status, "file transcription");
        return Err(err);
    }

    let body = response.text().await.map_err(|error| {
        AppError::Network(format!(
            "Could not read Deepgram's response ({error}). Try again."
        ))
    })?;
    parse_batch_response(&body, request.layout)
}

fn parse_batch_response(raw: &str, layout: AudioLayout) -> AppResult<Vec<SegmentDraft>> {
    let parsed: BatchResponse = serde_json::from_str(raw).map_err(|_| {
        AppError::Transcription(
            "Deepgram returned an unexpected response format. Try again.".into(),
        )
    })?;
    let mut segments: Vec<SegmentDraft> = parsed
        .results
        .utterances
        .into_iter()
        .filter_map(|utt| {
            let text = utt.transcript.trim().to_owned();
            if text.is_empty() {
                return None;
            }
            let start_ms = sec_to_ms(utt.start);
            let end_ms = sec_to_ms(utt.end).max(start_ms);
            let track = match (layout, utt.channel) {
                (AudioLayout::MeOthers, Some(0)) => Track::Me,
                _ => Track::Others,
            };
            Some(SegmentDraft {
                track,
                speaker_label: speaker_label(track, true, utt.speaker),
                start_ms,
                end_ms,
                text,
                is_final: true,
            })
        })
        .collect();
    segments.sort_by_key(|seg| seg.start_ms);
    Ok(segments)
}

fn sec_to_ms(seconds: f64) -> i64 {
    if !seconds.is_finite() || seconds <= 0.0 {
        return 0;
    }
    (seconds * 1_000.0).round() as i64
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_hdr_async;
    use tokio_tungstenite::tungstenite::handshake::server::{Request as WsReq, Response as WsResp};

    fn sample_config(ws_url: String, http_url: String) -> DeepgramConfig {
        DeepgramConfig {
            ws_url,
            http_url,
            keepalive_interval: Duration::from_millis(80),
            close_flush_timeout: Duration::from_secs(2),
            initial_backoff: Duration::from_millis(20),
            max_backoff: Duration::from_millis(60),
        }
    }

    fn dummy_frame(start_ms: i64, samples: usize) -> AudioFrame {
        AudioFrame {
            start_ms,
            samples: vec![42i16; samples],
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
    fn live_url_has_exact_params_and_forbids_keywords_and_diarize() {
        let diarized = build_live_url(
            "wss://api.deepgram.com/v1/listen",
            "nova-3",
            true,
            &SttHints::default(),
        );
        assert!(diarized.contains("model=nova-3"));
        assert!(diarized.contains("encoding=linear16"));
        assert!(diarized.contains("sample_rate=16000"));
        assert!(diarized.contains("channels=1"));
        assert!(diarized.contains("interim_results=true"));
        assert!(diarized.contains("smart_format=true"));
        assert!(diarized.contains("endpointing=300"));
        assert!(diarized.contains("diarize_model=latest"));
        assert!(!diarized.contains("keywords"));
        assert!(!diarized.contains("&diarize="));
        assert!(!diarized.contains("?diarize="));

        let plain = build_live_url(
            "wss://api.deepgram.com/v1/listen",
            "nova-3",
            false,
            &SttHints::default(),
        );
        assert!(!plain.contains("diarize_model"));
        assert!(!plain.contains("diarize="));
        assert!(!plain.contains("keywords"));
    }

    #[test]
    fn batch_url_params_are_exact() {
        let url = build_batch_url(
            "https://api.deepgram.com/v1/listen",
            "nova-3",
            &SttHints::default(),
            AudioLayout::Mixed,
        );
        assert!(url.contains("model=nova-3"));
        assert!(url.contains("smart_format=true"));
        assert!(url.contains("utterances=true"));
        assert!(url.contains("diarize_model=latest"));
        assert!(!url.contains("multichannel"));
        assert!(!url.contains("keywords"));
        assert!(!url.contains("&diarize="));

        let stereo = build_batch_url(
            "https://api.deepgram.com/v1/listen",
            "nova-3",
            &SttHints::default(),
            AudioLayout::MeOthers,
        );
        assert!(stereo.contains("multichannel=true"));
        assert!(stereo.contains("utterances=true"));
        assert!(stereo.contains("diarize_model=latest"));
        assert!(!stereo.contains("keywords"));
    }

    #[test]
    fn language_is_set_or_detected_on_both_urls() {
        let live = |language: Option<&str>| {
            build_live_url(
                "wss://api.deepgram.com/v1/listen",
                "nova-3",
                true,
                &SttHints {
                    language: language.map(Into::into),
                    terms: Vec::new(),
                },
            )
        };
        let file = |language: Option<&str>| {
            build_batch_url(
                "https://api.deepgram.com/v1/listen",
                "nova-3",
                &SttHints {
                    language: language.map(Into::into),
                    terms: Vec::new(),
                },
                AudioLayout::Mixed,
            )
        };
        assert!(live(Some("de")).contains("&language=de"));
        assert!(live(None).contains("&language=multi"));
        assert!(!live(None).contains("detect_language"));
        assert!(file(Some("ja")).contains("&language=ja"));
        assert!(!file(Some("ja")).contains("detect_language"));
        assert!(file(None).contains("&detect_language=true"));
        assert!(!file(None).contains("language=multi"));
        // `keyterm` works with `multi`.
        let both = build_live_url(
            "wss://api.deepgram.com/v1/listen",
            "nova-3",
            false,
            &SttHints {
                language: None,
                terms: vec!["Acme".into()],
            },
        );
        assert!(both.contains("&language=multi") && both.contains("&keyterm=Acme"));
    }

    #[tokio::test]
    async fn an_unknown_language_is_refused_before_anything_is_sent() {
        // Addresses nothing listens on: reaching the network would be a different error.
        let provider = DeepgramProvider::with_config(sample_config(
            "ws://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        ))
        .unwrap();
        let hints = SttHints {
            language: Some("en&model=nova-2".into()),
            terms: Vec::new(),
        };
        let (_frames, frame_rx) = mpsc::channel(1);
        let (event_tx, _events) = mpsc::channel(4);
        let error = provider
            .stream(
                SttStreamRequest {
                    api_key: Some(ApiKey::new("k")),
                    model: "nova-3".into(),
                    track: Track::Me,
                    diarize: false,
                    hints: hints.clone(),
                },
                frame_rx,
                event_tx,
            )
            .await
            .unwrap_err();
        assert!(matches!(error, AppError::InvalidInput(_)), "{error:?}");
        let error = provider
            .transcribe_file(SttBatchRequest {
                api_key: Some(ApiKey::new("k")),
                model: "nova-3".into(),
                audio_path: "/nonexistent/a.m4a".into(),
                hints,
                layout: crate::contracts::AudioLayout::Mixed,
                echo_suppression: false,
            })
            .await
            .unwrap_err();
        assert!(matches!(error, AppError::InvalidInput(_)), "{error:?}");
    }

    #[test]
    fn glossary_terms_become_keyterms_on_both_urls_and_never_keywords() {
        let hints = SttHints {
            language: None,
            terms: vec!["Acme Corp".to_owned(), "A&B #1".to_owned()],
        };
        for url in [
            build_live_url("wss://api.deepgram.com/v1/listen", "nova-3", true, &hints),
            build_batch_url(
                "https://api.deepgram.com/v1/listen",
                "nova-3",
                &hints,
                AudioLayout::Mixed,
            ),
        ] {
            assert!(
                url.ends_with("&keyterm=Acme%20Corp&keyterm=A%26B%20%231"),
                "{url}"
            );
            assert!(!url.contains("keywords"), "{url}");
            assert!(reqwest::Url::parse(&url).is_ok());
        }
        let old = build_batch_url(
            "https://api.deepgram.com/v1/listen",
            "nova-2",
            &hints,
            AudioLayout::Mixed,
        );
        assert!(!old.contains("keyterm") && !old.contains("keywords"));
    }

    #[tokio::test]
    async fn live_ws_sends_exact_query_and_auth_header() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (uri_tx, uri_rx) = tokio::sync::oneshot::channel();
        let (auth_tx, auth_rx) = tokio::sync::oneshot::channel();

        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let ws = accept_hdr_async(tcp, |req: &WsReq, resp: WsResp| {
                let _ = uri_tx.send(req.uri().to_string());
                let auth = req
                    .headers()
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                let _ = auth_tx.send(auth);
                Ok(resp)
            })
            .await
            .unwrap();
            let (mut tx, mut rx) = ws.split();
            while let Some(Ok(msg)) = rx.next().await {
                if let Message::Text(t) = msg
                    && t.contains("CloseStream")
                {
                    let _ = tx.close().await;
                    break;
                }
            }
        });

        let provider = DeepgramProvider::with_config(sample_config(
            format!("ws://{addr}/v1/listen"),
            format!("http://{addr}/v1/listen"),
        ))
        .unwrap();
        let (frames_tx, frames_rx) = mpsc::channel(8);
        let (events_tx, events_rx) = mpsc::channel(16);
        drop(frames_tx);

        provider
            .stream(
                SttStreamRequest {
                    api_key: Some(ApiKey::new("test-token-123")),
                    model: "nova-3".into(),
                    track: Track::Others,
                    diarize: true,
                    hints: Default::default(),
                },
                frames_rx,
                events_tx,
            )
            .await
            .unwrap();

        let uri = uri_rx.await.unwrap();
        let auth = auth_rx.await.unwrap();
        assert_eq!(auth.as_deref(), Some("Token test-token-123"));
        assert!(uri.contains("model=nova-3"));
        assert!(uri.contains("encoding=linear16"));
        assert!(uri.contains("sample_rate=16000"));
        assert!(uri.contains("channels=1"));
        assert!(uri.contains("interim_results=true"));
        assert!(uri.contains("smart_format=true"));
        assert!(uri.contains("endpointing=300"));
        assert!(uri.contains("diarize_model=latest"));
        assert!(!uri.contains("keywords"));
        assert!(!uri.contains("&diarize="));
        assert!(!uri.contains("?diarize="));

        let events = collect_events(events_rx).await;
        assert!(events.iter().any(|e| matches!(
            e,
            SttEvent::Status(SttStatusEvent {
                connection: SttConnection::Live,
                ..
            })
        )));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn keepalive_sent_during_silence_and_not_while_audio_flows() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (ka_during_audio_tx, ka_during_audio_rx) = tokio::sync::oneshot::channel();
        let (ka_during_silence_tx, ka_during_silence_rx) = tokio::sync::oneshot::channel();
        let mut ka_during_audio_tx = Some(ka_during_audio_tx);
        let mut ka_during_silence_tx = Some(ka_during_silence_tx);

        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let (mut tx, mut rx) = ws.split();
            let mut ka_count = 0usize;
            let mut binary_count = 0usize;
            while let Some(Ok(msg)) = rx.next().await {
                match msg {
                    Message::Binary(_) => {
                        binary_count += 1;
                        if binary_count == 4
                            && let Some(sender) = ka_during_audio_tx.take()
                        {
                            let _ = sender.send(ka_count);
                        }
                    }
                    Message::Text(t) if t.as_str() == KEEPALIVE_PAYLOAD => {
                        ka_count += 1;
                    }
                    Message::Text(t) if t.contains("CloseStream") => {
                        if let Some(sender) = ka_during_silence_tx.take() {
                            let _ = sender.send(ka_count);
                        }
                        let _ = tx.close().await;
                        break;
                    }
                    _ => {}
                }
            }
        });

        let provider = DeepgramProvider::with_config(sample_config(
            format!("ws://{addr}/v1/listen"),
            format!("http://{addr}/v1/listen"),
        ))
        .unwrap();
        let (frames_tx, frames_rx) = mpsc::channel(8);
        let (events_tx, _events_rx) = mpsc::channel(16);

        let stream_task = tokio::spawn(async move {
            provider
                .stream(
                    SttStreamRequest {
                        api_key: Some(ApiKey::new("k")),
                        model: "nova-3".into(),
                        track: Track::Me,
                        diarize: false,
                        hints: Default::default(),
                    },
                    frames_rx,
                    events_tx,
                )
                .await
        });

        // Audio flowing faster than keepalive_interval (80 ms): 4 frames every 30 ms.
        for i in 0..4 {
            frames_tx.send(dummy_frame(i * 30, 480)).await.unwrap();
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert_eq!(ka_during_audio_rx.await.unwrap(), 0);

        // Silence long enough for at least 2 KeepAlive text frames.
        tokio::time::sleep(Duration::from_millis(210)).await;
        drop(frames_tx);

        assert!(ka_during_silence_rx.await.unwrap() >= 2);
        stream_task.await.unwrap().unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn timestamps_speaker_splitting_interim_final_and_close_flush() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let (mut tx, mut rx) = ws.split();
            let mut got_frames = 0usize;
            while let Some(Ok(msg)) = rx.next().await {
                match msg {
                    Message::Binary(_) => {
                        got_frames += 1;
                        if got_frames == 2 {
                            // Interim result
                            let interim = r#"{
                                "type":"Results","is_final":false,"start":0.0,"duration":1.0,
                                "channel":{"alternatives":[{"transcript":"hello","words":[
                                    {"word":"hello","punctuated_word":"Hello","start":0.2,"end":0.6,"speaker":0}
                                ]}]}
                            }"#;
                            tx.send(Message::Text(interim.into())).await.unwrap();
                            // Malformed JSON must not panic or close the stream.
                            tx.send(Message::Text("{not valid json".into()))
                                .await
                                .unwrap();
                            // Empty transcript must be skipped.
                            tx.send(Message::Text(
                                r#"{"type":"Results","is_final":true,"channel":{"alternatives":[{"transcript":"   ","words":[]}]}}"#
                                    .into(),
                            ))
                            .await
                            .unwrap();
                        }
                    }
                    Message::Text(t) if t.contains("CloseStream") => {
                        // Emit final split across speakers spanning a 5 s gap between frame 1 (0..1s) and frame 2 (6..7s).
                        let final_msg = r#"{
                            "type":"Results","is_final":true,"start":0.0,"duration":2.0,
                            "channel":{"alternatives":[{"transcript":"Hello world bye","words":[
                                {"word":"hello","punctuated_word":"Hello,","start":0.2,"end":0.8,"speaker":0},
                                {"word":"world","punctuated_word":"world.","start":0.8,"end":1.0,"speaker":0},
                                {"word":"bye","punctuated_word":"Bye!","start":1.0,"end":1.5,"speaker":1}
                            ]}]}
                        }"#;
                        tx.send(Message::Text(final_msg.into())).await.unwrap();
                        let _ = tx.close().await;
                        break;
                    }
                    _ => {}
                }
            }
        });

        let provider = DeepgramProvider::with_config(sample_config(
            format!("ws://{addr}/v1/listen"),
            format!("http://{addr}/v1/listen"),
        ))
        .unwrap();
        let (frames_tx, frames_rx) = mpsc::channel(8);
        let (events_tx, events_rx) = mpsc::channel(32);

        frames_tx.send(dummy_frame(0, 16_000)).await.unwrap();
        frames_tx.send(dummy_frame(6_000, 16_000)).await.unwrap();
        // Give the server a moment to receive both frames before closing.
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            drop(frames_tx);
        });

        provider
            .stream(
                SttStreamRequest {
                    api_key: Some(ApiKey::new("k")),
                    model: "nova-3".into(),
                    track: Track::Others,
                    diarize: true,
                    hints: Default::default(),
                },
                frames_rx,
                events_tx,
            )
            .await
            .unwrap();

        let segments: Vec<_> = collect_events(events_rx)
            .await
            .into_iter()
            .filter_map(|e| match e {
                SttEvent::Segment(s) => Some(s),
                _ => None,
            })
            .collect();
        assert_eq!(segments.len(), 3);

        assert!(!segments[0].is_final);
        assert_eq!(segments[0].speaker_label, "Speaker 1");
        assert_eq!(segments[0].start_ms, 200);

        assert!(segments[1].is_final);
        assert_eq!(segments[1].speaker_label, "Speaker 1");
        assert_eq!(segments[1].text, "Hello, world.");
        assert_eq!(segments[1].start_ms, 200);
        assert_eq!(segments[1].end_ms, 1_000);

        assert!(segments[2].is_final);
        assert_eq!(segments[2].speaker_label, "Speaker 2");
        assert_eq!(segments[2].text, "Bye!");
        assert_eq!(segments[2].start_ms, 6_000);
        assert_eq!(segments[2].end_ms, 6_500);

        server.await.unwrap();
    }

    #[tokio::test]
    async fn reconnects_and_resets_stream_clock() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel();
        let (replied_tx, replied_rx) = tokio::sync::oneshot::channel();

        let server = tokio::spawn(async move {
            // Connection 1: drop the entire socket after receiving one frame.
            let (tcp1, _) = listener.accept().await.unwrap();
            let mut ws1 = tokio_tungstenite::accept_async(tcp1).await.unwrap();
            let _ = ws1.next().await;
            drop(ws1);
            let _ = dropped_tx.send(());

            // Connection 2: receive frame starting at 42_000 ms, reply with stream t=0.2..0.7s.
            let (tcp2, _) = listener.accept().await.unwrap();
            let ws2 = tokio_tungstenite::accept_async(tcp2).await.unwrap();
            let (mut tx2, mut rx2) = ws2.split();
            let mut replied_tx = Some(replied_tx);
            while let Some(Ok(msg)) = rx2.next().await {
                if let Message::Binary(_) = msg {
                    let final_msg = r#"{
                        "type":"Results","is_final":true,"start":0.2,"duration":0.5,
                        "channel":{"alternatives":[{"transcript":"back","words":[
                            {"word":"back","punctuated_word":"Back.","start":0.2,"end":0.7,"speaker":0}
                        ]}]}
                    }"#;
                    tx2.send(Message::Text(final_msg.into())).await.unwrap();
                    if let Some(sender) = replied_tx.take() {
                        let _ = sender.send(());
                    }
                } else if let Message::Text(t) = msg
                    && t.contains("CloseStream")
                {
                    let _ = tx2.close().await;
                    break;
                }
            }
        });

        let provider = DeepgramProvider::with_config(sample_config(
            format!("ws://{addr}/v1/listen"),
            format!("http://{addr}/v1/listen"),
        ))
        .unwrap();
        let (frames_tx, frames_rx) = mpsc::channel(8);
        let (events_tx, events_rx) = mpsc::channel(32);

        let driver = tokio::spawn(async move {
            frames_tx.send(dummy_frame(0, 16_000)).await.unwrap();
            let _ = dropped_rx.await;
            // Allow backoff + reconnect handshake before sending the next frame.
            tokio::time::sleep(Duration::from_millis(120)).await;
            frames_tx.send(dummy_frame(42_000, 16_000)).await.unwrap();
            let _ = replied_rx.await;
            drop(frames_tx);
        });

        provider
            .stream(
                SttStreamRequest {
                    api_key: Some(ApiKey::new("k")),
                    model: "nova-3".into(),
                    track: Track::Me,
                    diarize: false,
                    hints: Default::default(),
                },
                frames_rx,
                events_tx,
            )
            .await
            .unwrap();
        driver.await.unwrap();

        let events = collect_events(events_rx).await;
        let connections: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                SttEvent::Status(s) => Some(s.connection),
                _ => None,
            })
            .collect();
        assert!(connections.contains(&SttConnection::Reconnecting));
        assert!(
            connections
                .iter()
                .filter(|c| **c == SttConnection::Live)
                .count()
                >= 2
        );

        let seg = events
            .iter()
            .find_map(|e| match e {
                SttEvent::Segment(s) => Some(s),
                _ => None,
            })
            .unwrap();
        assert_eq!(seg.speaker_label, "Me");
        assert_eq!(seg.start_ms, 42_200);
        assert_eq!(seg.end_ms, 42_700);
        server.await.unwrap();
    }

    async fn serve_http_status(
        status_line: &'static str,
        body: &'static str,
    ) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let handle = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                hits_clone.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                if hits_clone.load(Ordering::SeqCst) >= 2 {
                    break;
                }
            }
        });
        (addr.to_string(), hits, handle)
    }

    #[tokio::test]
    async fn ws_401_and_400_do_not_retry() {
        for status in ["401 Unauthorized", "400 Bad Request"] {
            let (addr, hits, handle) = serve_http_status(status, "{}").await;
            let provider = DeepgramProvider::with_config(sample_config(
                format!("ws://{addr}/v1/listen"),
                format!("http://{addr}/v1/listen"),
            ))
            .unwrap();
            let (_frames_tx, frames_rx) = mpsc::channel(4);
            let (events_tx, _events_rx) = mpsc::channel(8);

            let err = provider
                .stream(
                    SttStreamRequest {
                        api_key: Some(ApiKey::new("secret-should-not-leak")),
                        model: "nova-3".into(),
                        track: Track::Me,
                        diarize: false,
                        hints: Default::default(),
                    },
                    frames_rx,
                    events_tx,
                )
                .await
                .unwrap_err();
            assert!(!err.to_string().contains("secret-should-not-leak"));
            assert_eq!(
                hits.load(Ordering::SeqCst),
                1,
                "status {status} must not retry"
            );
            handle.abort();
        }
    }

    #[tokio::test]
    async fn batch_streams_file_and_parses_utterances() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (req_tx, req_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req_buf = Vec::new();
            let mut tmp = [0u8; 4096];
            loop {
                let n = sock.read(&mut tmp).await.unwrap();
                if n == 0 {
                    break;
                }
                req_buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header_text = String::from_utf8_lossy(&req_buf[..pos]).to_string();
                    let expected = header_text
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if req_buf.len() - (pos + 4) >= expected {
                        let _ = req_tx.send((header_text, req_buf[pos + 4..].to_vec()));
                        break;
                    }
                }
            }
            let body = r#"{
                "results": {
                    "utterances": [
                        {"start": 0.5, "end": 2.25, "transcript": "Hello team.", "speaker": 0},
                        {"start": 3.0, "end": 4.0, "transcript": "   ", "speaker": 1},
                        {"start": 4.2, "end": 6.0, "transcript": "Let's begin.", "speaker": 1}
                    ]
                }
            }"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let dir = tempfile::tempdir().unwrap();
        let audio_path = dir.path().join("sample.m4a");
        let payload = vec![0xABu8; 1024];
        std::fs::write(&audio_path, &payload).unwrap();

        let provider = DeepgramProvider::with_config(sample_config(
            format!("ws://{addr}/v1/listen"),
            format!("http://{addr}/v1/listen"),
        ))
        .unwrap();
        let segments = provider
            .transcribe_file(SttBatchRequest {
                api_key: Some(ApiKey::new("batch-key-999")),
                model: "nova-3".into(),
                audio_path,
                hints: Default::default(),
                layout: Default::default(),
                echo_suppression: false,
            })
            .await
            .unwrap();

        let (headers, body) = req_rx.await.unwrap();
        let first_line = headers.lines().next().unwrap();
        assert!(first_line.starts_with("POST /v1/listen?"));
        assert!(first_line.contains("smart_format=true"));
        assert!(first_line.contains("utterances=true"));
        assert!(first_line.contains("diarize_model=latest"));
        assert!(!first_line.contains("keywords"));
        assert!(!first_line.contains("&diarize="));
        assert!(
            headers
                .lines()
                .any(|l| l.eq_ignore_ascii_case("authorization: Token batch-key-999"))
        );
        assert_eq!(body, payload);

        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].track, Track::Others);
        assert_eq!(segments[0].speaker_label, "Speaker 1");
        assert_eq!(segments[0].start_ms, 500);
        assert_eq!(segments[0].end_ms, 2_250);
        assert_eq!(segments[0].text, "Hello team.");
        assert!(segments[0].is_final);
        assert_eq!(segments[1].speaker_label, "Speaker 2");
        assert_eq!(segments[1].text, "Let's begin.");
        server.await.unwrap();
    }

    #[test]
    fn malformed_batch_and_live_json_do_not_panic() {
        let mut clock = StreamClock::default();
        assert!(parse_live_message("{{{", Track::Others, true, &mut clock).is_empty());
        assert!(
            parse_live_message(r#"{"type":"Metadata"}"#, Track::Others, true, &mut clock)
                .is_empty()
        );
        assert!(parse_batch_response("not json", AudioLayout::Mixed).is_err());
    }

    #[test]
    fn multichannel_batch_parses_channels_with_and_without_speaker() {
        let raw = r#"{
            "results": {
                "utterances": [
                    {"start": 2.0, "end": 3.0, "transcript": "No speaker field.", "channel": 1},
                    {"start": 0.5, "end": 1.2, "transcript": "I am speaking.", "channel": 0, "speaker": 0},
                    {"start": 1.4, "end": 1.9, "transcript": "Guest reply.", "channel": 1, "speaker": 1},
                    {"start": 3.5, "end": 4.0, "transcript": "   ", "channel": 0}
                ]
            }
        }"#;

        let segments = parse_batch_response(raw, AudioLayout::MeOthers).unwrap();
        assert_eq!(segments.len(), 3);

        // Ordered by start_ms.
        assert_eq!(segments[0].track, Track::Me);
        assert_eq!(segments[0].speaker_label, "Me");
        assert_eq!(segments[0].start_ms, 500);
        assert_eq!(segments[0].text, "I am speaking.");

        assert_eq!(segments[1].track, Track::Others);
        assert_eq!(segments[1].speaker_label, "Speaker 2");
        assert_eq!(segments[1].start_ms, 1_400);
        assert_eq!(segments[1].text, "Guest reply.");

        assert_eq!(segments[2].track, Track::Others);
        assert_eq!(segments[2].speaker_label, "Others");
        assert_eq!(segments[2].start_ms, 2_000);
        assert_eq!(segments[2].text, "No speaker field.");
    }

    #[tokio::test]
    async fn batch_me_others_sends_multichannel_query_param() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (req_tx, req_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req_buf = Vec::new();
            let mut tmp = [0u8; 4096];
            loop {
                let n = sock.read(&mut tmp).await.unwrap();
                if n == 0 {
                    break;
                }
                req_buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header_text = String::from_utf8_lossy(&req_buf[..pos]).to_string();
                    let _ = req_tx.send(header_text);
                    break;
                }
            }
            let body = r#"{
                "results": {
                    "utterances": [
                        {"start": 0.1, "end": 0.8, "transcript": "Hi", "channel": 0},
                        {"start": 1.0, "end": 1.8, "transcript": "Hello", "channel": 1}
                    ]
                }
            }"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let dir = tempfile::tempdir().unwrap();
        let audio_path = dir.path().join("call.m4a");
        std::fs::write(&audio_path, [1u8, 2, 3, 4]).unwrap();

        let provider = DeepgramProvider::with_config(sample_config(
            format!("ws://{addr}/v1/listen"),
            format!("http://{addr}/v1/listen"),
        ))
        .unwrap();
        let segments = provider
            .transcribe_file(SttBatchRequest {
                api_key: Some(ApiKey::new("stereo-key")),
                model: "nova-3".into(),
                audio_path,
                hints: SttHints::default(),
                layout: AudioLayout::MeOthers,
                echo_suppression: false,
            })
            .await
            .unwrap();

        let headers = req_rx.await.unwrap();
        let first_line = headers.lines().next().unwrap();
        assert!(first_line.contains("multichannel=true"), "{first_line}");
        assert!(first_line.contains("utterances=true"), "{first_line}");
        assert!(first_line.contains("diarize_model=latest"), "{first_line}");
        assert_eq!(segments.len(), 2);
        assert_eq!(
            (segments[0].track, segments[0].speaker_label.as_str()),
            (Track::Me, "Me")
        );
        assert_eq!(
            (segments[1].track, segments[1].speaker_label.as_str()),
            (Track::Others, "Others")
        );
        server.await.unwrap();
    }
}
