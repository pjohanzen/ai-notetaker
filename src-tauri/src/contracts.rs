//! Shared contracts between modules and across IPC. Mirrored by `src/types/ipc.ts`.
//!
//! Owned by the architect: workers treat this file as read-only.
//!
//! Conventions
//! - Times inside a meeting are `i64` milliseconds since recording started ("meeting time").
//! - Calendar times are RFC 3339 UTC strings.
//! - Citations are `[MM:SS]`. Minutes are not capped at 59, so 1h15m30s is `[75:30]`.

use std::{fmt, future::Future, path::PathBuf, pin::Pin};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

/// Sample rate of every [`AudioFrame`] handed to speech-to-text.
pub const STT_SAMPLE_RATE_HZ: u32 = 16_000;
/// Level meter cadence: 80 ms is 12.5 Hz, inside the 10-15 Hz budget.
pub const LEVEL_EVENT_INTERVAL_MS: u64 = 80;
/// Capacity of each per-track frame channel. A full channel drops frames; it never grows.
pub const FRAME_CHANNEL_CAPACITY: usize = 128;
/// Capacity of the channel carrying transcription events back.
pub const STT_EVENT_CHANNEL_CAPACITY: usize = 256;

pub type AppResult<T> = Result<T, AppError>;
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Serialized to the UI as `{ "kind": "...", "message": "..." }`.
#[derive(Debug, Clone, thiserror::Error, Serialize)]
#[serde(tag = "kind", content = "message", rename_all = "snake_case")]
pub enum AppError {
    #[error("Not implemented yet: {0}")]
    NotImplemented(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    InvalidInput(String),
    /// No vault folder has been chosen, or the chosen one is gone.
    #[error("{0}")]
    VaultMissing(String),
    #[error("{0}")]
    MissingApiKey(String),
    #[error("{0}")]
    MicrophoneDenied(String),
    #[error("{0}")]
    SystemAudioDenied(String),
    /// Something is already recording, or the meeting is busy.
    #[error("{0}")]
    Busy(String),
    #[error("{0}")]
    Storage(String),
    #[error("{0}")]
    Audio(String),
    #[error("{0}")]
    Transcription(String),
    #[error("{0}")]
    Llm(String),
    #[error("{0}")]
    Network(String),
    #[error("{0}")]
    Keychain(String),
}

/// An API key. `Debug` is redacted so a key cannot reach a log by accident.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The raw key. Only for building an auth header or writing the Keychain.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(redacted)")
    }
}

// ---------------------------------------------------------------- meetings

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Track {
    /// The user's microphone.
    Me,
    /// Everything the Mac plays: the other participants.
    Others,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeetingStatus {
    Recording,
    /// Finishing a recording, or importing and transcribing a file.
    Processing,
    Ready,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meeting {
    pub id: String,
    pub title: String,
    pub created_at: String,
    pub duration_sec: u32,
    /// Absolute path of the local recording. `None` once purged.
    pub audio_path: Option<String>,
    pub audio_expires_at: Option<String>,
    pub status: MeetingStatus,
    /// Absolute path of the meeting's `.md` file.
    pub vault_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub id: String,
    pub meeting_id: String,
    pub track: Track,
    /// "Me", "Others", or "Speaker N" (1-based) when diarized.
    pub speaker_label: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    /// Interim segments are shown live and replaced; only final ones are stored.
    pub is_final: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteAnchor {
    pub id: String,
    pub meeting_id: String,
    /// 0-based line in the raw notes.
    pub line_index: u32,
    pub timestamp_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnchorDraft {
    pub line_index: u32,
    pub timestamp_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MeetingDetail {
    pub meeting: Meeting,
    pub raw_notes: String,
    pub enhanced_notes: Option<String>,
    /// Ordered by `start_ms`.
    pub segments: Vec<TranscriptSegment>,
    /// Ordered by `line_index`.
    pub anchors: Vec<NoteAnchor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchSource {
    Title,
    Notes,
    Transcript,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchHit {
    pub meeting_id: String,
    pub meeting_title: String,
    pub created_at: String,
    pub source: SearchSource,
    /// Plain text. Matches are wrapped in U+E000 (start) and U+E001 (end), never HTML.
    pub snippet: String,
    /// Set for transcript hits, so the UI can jump to the moment.
    pub start_ms: Option<i64>,
}

// ---------------------------------------------------------------- settings

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LlmProviderKind {
    Anthropic,
    OpenaiCompatible,
    Ollama,
}

/// Applies to recordings finished after the change; it never shortens the life of
/// existing ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioRetention {
    #[serde(rename = "days_7")]
    Days7,
    #[serde(rename = "days_14")]
    Days14,
    #[serde(rename = "days_30")]
    Days30,
    /// Kept until notes are enhanced successfully, then deleted at once.
    AfterEnhancement,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub vault_path: Option<String>,
    pub stt_model: String,
    pub llm_provider: LlmProviderKind,
    /// `None` uses the provider's own endpoint.
    pub llm_base_url: Option<String>,
    /// Empty until the user picks one; enhancement then asks for it.
    pub llm_model: String,
    pub audio_retention: AudioRetention,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            vault_path: None,
            stt_model: "nova-3".into(),
            llm_provider: LlmProviderKind::Anthropic,
            llm_base_url: None,
            llm_model: String::new(),
            audio_retention: AudioRetention::Days14,
        }
    }
}

/// Which key a secret operation refers to. Keys are write-only from the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretId {
    Deepgram,
    Anthropic,
    OpenaiCompatible,
}

/// Whether each key is saved. Never carries the key itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SecretsStatus {
    pub deepgram: bool,
    pub anthropic: bool,
    pub openai_compatible: bool,
}

// ------------------------------------------------------------- permissions

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionState {
    Granted,
    Denied,
    NotDetermined,
    /// macOS would not say. Recording may proceed, but silence must raise a warning.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PermissionReport {
    pub microphone: PermissionState,
    pub system_audio: PermissionState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyPane {
    Microphone,
    SystemAudio,
}

// ------------------------------------------------------------------- audio

/// 16 kHz mono PCM for one track. Silent stretches are skipped rather than sent, so
/// consecutive frames can have a gap between them: `start_ms` is the only truth about
/// when the audio happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioFrame {
    pub start_ms: i64,
    pub samples: Vec<i16>,
}

pub struct CaptureConfig {
    /// Where to write the stereo AAC `.m4a`: left is `Me`, right is `Others`.
    pub recording_path: PathBuf,
}

/// Where capture delivers its output. Nothing here may block the audio path: use
/// `try_send`, and count what a full channel forces it to drop.
pub struct CaptureOutputs {
    pub mic_frames: mpsc::Sender<AudioFrame>,
    pub system_frames: mpsc::Sender<AudioFrame>,
    /// Called every [`LEVEL_EVENT_INTERVAL_MS`] from a worker thread, never from an
    /// audio callback.
    pub on_level: Box<dyn Fn(LevelEvent) + Send>,
    pub on_warning: Box<dyn Fn(CaptureWarning) + Send>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureSummary {
    pub duration_ms: i64,
    pub recording_path: PathBuf,
}

// ------------------------------------------------------------------ speech

/// A transcript segment before storage gives it an id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentDraft {
    pub track: Track,
    pub speaker_label: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    pub is_final: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SttEvent {
    Segment(SegmentDraft),
    Status(SttStatusEvent),
}

#[derive(Debug, Clone)]
pub struct SttStreamRequest {
    pub api_key: ApiKey,
    pub model: String,
    pub track: Track,
    /// Separate the voices on this track. On for `Others`, off for `Me`.
    pub diarize: bool,
}

#[derive(Debug, Clone)]
pub struct SttBatchRequest {
    pub api_key: ApiKey,
    pub model: String,
    pub audio_path: PathBuf,
}

/// Speech-to-text, whoever provides it. Deepgram is the only Phase 1 implementation.
///
/// PLANNED (Phase 2): an offline whisper.cpp provider implements this same trait.
pub trait SttProvider: Send + Sync {
    /// Transcribe one live track until `frames` closes, then flush and return once the
    /// last final segment has been delivered. Timestamps are in meeting time.
    fn stream<'a>(
        &'a self,
        request: SttStreamRequest,
        frames: mpsc::Receiver<AudioFrame>,
        events: mpsc::Sender<SttEvent>,
    ) -> BoxFuture<'a, AppResult<()>>;

    /// Transcribe a finished file. Every segment returned is final, on track `Others`.
    fn transcribe_file<'a>(
        &'a self,
        request: SttBatchRequest,
    ) -> BoxFuture<'a, AppResult<Vec<SegmentDraft>>>;
}

// --------------------------------------------------------------------- llm

#[derive(Debug, Clone)]
pub struct LlmRequest {
    /// `None` for Ollama, or an OpenAI-compatible server that needs no key.
    pub api_key: Option<ApiKey>,
    pub base_url: Option<String>,
    pub model: String,
    pub system: String,
    pub user: String,
    pub max_output_tokens: u32,
}

pub trait LlmProvider: Send + Sync {
    /// Return the complete response text. A truncated or refused response is an error,
    /// never partial notes.
    fn complete<'a>(&'a self, request: LlmRequest) -> BoxFuture<'a, AppResult<String>>;
}

// ------------------------------------------------------------------ events

pub mod event {
    pub const AUDIO_LEVEL: &str = "audio-level";
    pub const CAPTURE_WARNING: &str = "capture-warning";
    pub const RECORDING_STATE: &str = "recording-state";
    pub const TRANSCRIPT_SEGMENT: &str = "transcript-segment";
    pub const STT_STATUS: &str = "stt-status";
    pub const IMPORT_PROGRESS: &str = "import-progress";
}

/// Peaks are linear, 0.0 to 1.0, over the interval since the previous event.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct LevelEvent {
    pub mic_peak: f32,
    pub system_peak: f32,
    pub elapsed_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureWarningKind {
    /// The track has delivered only digital silence although audio should be present.
    NoSignal,
    FramesDropped,
    DeviceChanged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CaptureWarning {
    pub track: Track,
    pub kind: CaptureWarningKind,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RecordingState {
    /// `None` when nothing is recording.
    pub meeting_id: Option<String>,
    pub elapsed_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SttConnection {
    Connecting,
    Live,
    Reconnecting,
    Closed,
    /// Transcription is off for this track; the recording itself continues.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SttStatusEvent {
    pub track: Track,
    pub connection: SttConnection,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportStage {
    Converting,
    Transcribing,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImportProgress {
    pub meeting_id: String,
    pub stage: ImportStage,
    pub message: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_key_debug_is_redacted() {
        let shown = format!("{:?}", ApiKey::new("super-secret"));
        assert!(!shown.contains("super-secret"));
    }

    #[test]
    fn errors_serialize_as_kind_and_message() {
        let json = serde_json::to_value(AppError::MissingApiKey("Add a key".into())).unwrap();
        assert_eq!(json["kind"], "missing_api_key");
        assert_eq!(json["message"], "Add a key");
    }

    #[test]
    fn retention_names_match_the_typescript_contract() {
        let json = serde_json::to_string(&AudioRetention::Days14).unwrap();
        assert_eq!(json, "\"days_14\"");
    }
}
