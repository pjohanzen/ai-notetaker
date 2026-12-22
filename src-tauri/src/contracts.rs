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
    /// Local-Only mode stopped content from leaving this Mac. The UI may offer to send it
    /// once, by repeating the call with `allow_cloud`.
    #[error("{0}")]
    CloudBlocked(String),
    /// A local model has to be downloaded first.
    #[error("{0}")]
    ModelMissing(String),
    #[error("{0}")]
    CalendarDenied(String),
    #[error("{0}")]
    LocalModel(String),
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

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MeetingDetail {
    pub meeting: Meeting,
    pub raw_notes: String,
    pub enhanced_notes: Option<String>,
    /// Ordered by `start_ms`.
    pub segments: Vec<TranscriptSegment>,
    /// Ordered by `line_index`.
    pub anchors: Vec<NoteAnchor>,
    /// Who each `speaker_label` is, where known. The transcript keeps its own labels.
    pub speakers: Vec<MeetingSpeaker>,
    pub attendees: Vec<Attendee>,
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

/// Where meeting content may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyMode {
    /// Deepgram transcribes; the configured LLM and embedding providers are used.
    CloudFast,
    /// Nothing about a meeting leaves this Mac unless the user overrides one request.
    LocalOnly,
}

/// Embeddings are optional. Without them, memory search uses keywords only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmbeddingProviderKind {
    None,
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
    pub privacy_mode: PrivacyMode,
    /// Which installed model Local-Only mode transcribes with.
    pub whisper_model: ModelId,
    pub embedding_provider: EmbeddingProviderKind,
    pub embedding_base_url: Option<String>,
    pub embedding_model: String,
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
            privacy_mode: PrivacyMode::CloudFast,
            whisper_model: ModelId::WhisperBase,
            embedding_provider: EmbeddingProviderKind::None,
            embedding_base_url: None,
            embedding_model: String::new(),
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
    /// Separate from the LLM key, which must never reach a different host.
    Embeddings,
}

/// Whether each key is saved. Never carries the key itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SecretsStatus {
    pub deepgram: bool,
    pub anthropic: bool,
    pub openai_compatible: bool,
    pub embeddings: bool,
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
    Calendars,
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
    /// `None` for a provider that runs on this Mac.
    pub api_key: Option<ApiKey>,
    pub model: String,
    pub track: Track,
    /// Separate the voices on this track. On for `Others`, off for `Me`.
    pub diarize: bool,
}

#[derive(Debug, Clone)]
pub struct SttBatchRequest {
    /// `None` for a provider that runs on this Mac.
    pub api_key: Option<ApiKey>,
    pub model: String,
    pub audio_path: PathBuf,
}

/// Speech-to-text, whoever provides it: Deepgram, or whisper.cpp on this Mac.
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

// ------------------------------------------------------------ local models

/// Models are downloaded on request, never bundled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelId {
    WhisperBase,
    WhisperSmall,
    WhisperTurbo,
    /// Speaker embeddings, run by Core ML.
    VoiceEmbedding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ModelState {
    NotInstalled,
    Downloading { received_bytes: u64 },
    Installed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelInfo {
    pub id: ModelId,
    pub name: String,
    /// One plain sentence to help someone choose.
    pub description: String,
    pub size_bytes: u64,
    /// Credit the licence requires, shown beside the model.
    pub attribution: String,
    pub status: ModelState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelProgress {
    pub id: ModelId,
    pub received_bytes: u64,
    pub total_bytes: u64,
    pub status: ModelState,
    /// Set when the download failed or was cancelled.
    pub message: Option<String>,
}

// ------------------------------------------------------------------ memory

/// Reciprocal Rank Fusion constant.
pub const RRF_K: f64 = 60.0;

#[derive(Debug, Clone)]
pub struct EmbeddingRequest {
    pub api_key: Option<ApiKey>,
    pub base_url: Option<String>,
    pub model: String,
    pub inputs: Vec<String>,
}

pub trait EmbeddingProvider: Send + Sync {
    /// One unit-length vector per input, in order. A count or dimension mismatch is an
    /// error.
    fn embed<'a>(&'a self, request: EmbeddingRequest) -> BoxFuture<'a, AppResult<Vec<Vec<f32>>>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RetrievalMode {
    Hybrid,
    /// No embeddings were usable; keyword ranking only. The UI says so.
    KeywordOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemoryStatus {
    pub chunks: u32,
    /// Chunks embedded with the model currently configured.
    pub embedded: u32,
    pub mode: RetrievalMode,
    /// Why search is keyword-only, when it is.
    pub reason: Option<String>,
}

/// One earlier turn of the conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatTurn {
    pub question: String,
    pub answer: String,
}

/// Shown as `[Meeting Title @ MM:SS]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemoryCitation {
    pub meeting_id: String,
    pub meeting_title: String,
    pub created_at: String,
    /// `None` when the source is a note with no known time.
    pub start_ms: Option<i64>,
    pub has_audio: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemoryAnswer {
    /// Markdown. `[[n]]` marks where `citations[n]` belongs. The backend emits a marker only
    /// for a source it really retrieved, so titles can repeat or contain brackets safely.
    pub text: String,
    pub citations: Vec<MemoryCitation>,
    /// False when nothing relevant was found. `text` then says so and no LLM was called.
    pub grounded: bool,
    pub mode: RetrievalMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitmentStatus {
    Open,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Commitment {
    pub id: String,
    pub meeting_id: String,
    pub meeting_title: String,
    pub owner: Option<String>,
    pub text: String,
    pub status: CommitmentStatus,
    /// As spoken, for example "by Friday". Never turned into a date.
    pub due_hint: Option<String>,
    pub timestamp_ms: Option<i64>,
    pub created_at: String,
}

/// What a person can write, or what enhancement extracts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitmentDraft {
    pub owner: Option<String>,
    pub text: String,
    pub due_hint: Option<String>,
    pub timestamp_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct CommitmentFilter {
    pub meeting_id: Option<String>,
    pub status: Option<CommitmentStatus>,
}

// ---------------------------------------------------------------- speakers

/// Measured with the pinned Core ML model on clean synthetic voices: the same voice scored
/// 0.71 to 0.94, different voices at most 0.59. Real calls are noisier, so naming someone
/// without asking needs a clear score and a clear lead over the runner-up.
pub const VOICE_AUTO_THRESHOLD: f32 = 0.78;
pub const VOICE_SUGGEST_THRESHOLD: f32 = 0.65;
pub const VOICE_MIN_LEAD: f32 = 0.10;
/// Less speech than this is never compared with a stored voiceprint.
pub const VOICE_MIN_MATCH_MS: i64 = 4_000;
/// Less speech than this never becomes a stored voiceprint.
pub const VOICE_MIN_ENROLL_MS: i64 = 8_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeakerMatchState {
    Unknown,
    /// Probably this person; waiting for a yes or no.
    Suggested,
    /// Named automatically; one click undoes it.
    Auto,
    /// A person said so.
    Confirmed,
    /// A person said no to the suggestion. Never suggested again for this meeting.
    Dismissed,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MeetingSpeaker {
    /// Matches `TranscriptSegment::speaker_label`.
    pub label: String,
    pub speaker_id: Option<String>,
    pub speaker_name: Option<String>,
    pub state: SpeakerMatchState,
    pub score: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Speaker {
    pub id: String,
    pub name: String,
    pub voiceprints: u32,
    pub meetings: u32,
}

/// Who a voice should be: someone already known, or a new person.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SpeakerTarget {
    Existing { speaker_id: String },
    New { name: String },
}

// ---------------------------------------------------------------- calendar

/// How long before a meeting its brief appears.
pub const BRIEF_LEAD_MINUTES: i64 = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attendee {
    pub name: Option<String>,
    /// Lowercased.
    pub email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CalendarEvent {
    /// Identifies one occurrence, stable across refreshes.
    pub id: String,
    /// Shared by every occurrence of a recurring event.
    pub series_id: Option<String>,
    pub title: String,
    pub starts_at: String,
    pub ends_at: String,
    pub calendar_name: String,
    /// Everyone invited except the user.
    pub attendees: Vec<Attendee>,
}

/// Built only from stored meetings; no LLM is involved, so nothing in it is generated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MeetingBrief {
    pub event: CalendarEvent,
    /// Most recent first. Empty when there is no history with these people.
    pub past_meetings: Vec<PastMeeting>,
    pub open_commitments: Vec<Commitment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchReason {
    SameSeries,
    SharedAttendees,
    SimilarTitle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PastMeeting {
    pub meeting_id: String,
    pub title: String,
    pub created_at: String,
    pub reason: MatchReason,
    /// Opening lines of that meeting's own notes, quoted.
    pub excerpt: Option<String>,
}

// ------------------------------------------------------------------ events

/// Speakers, commitments or the memory index of a meeting were updated in the background.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MeetingInsights {
    pub meeting_id: String,
    /// A step that could not run, in words the user can act on.
    pub warning: Option<String>,
}

pub mod event {
    pub const AUDIO_LEVEL: &str = "audio-level";
    pub const CAPTURE_WARNING: &str = "capture-warning";
    pub const RECORDING_STATE: &str = "recording-state";
    pub const TRANSCRIPT_SEGMENT: &str = "transcript-segment";
    pub const STT_STATUS: &str = "stt-status";
    pub const IMPORT_PROGRESS: &str = "import-progress";
    pub const MODEL_PROGRESS: &str = "model-progress";
    /// Payload: [`super::MeetingInsights`].
    pub const MEETING_INSIGHTS: &str = "meeting-insights";
    pub const CALENDAR_CHANGED: &str = "calendar-changed";
    /// Payload: a [`super::MeetingBrief`] for a meeting that is about to start.
    pub const BRIEF_READY: &str = "brief-ready";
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
