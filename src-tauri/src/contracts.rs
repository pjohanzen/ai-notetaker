//! Shared contracts between modules and across IPC. Mirrored by `src/types/ipc.ts`.
//!
//! Owned by the architect: workers treat this file as read-only.
//!
//! Conventions
//! - Times inside a meeting are `i64` milliseconds since recording started ("meeting time").
//! - Calendar times are RFC 3339 UTC strings.
//! - Citations are `[MM:SS]`. Minutes are not capped at 59, so 1h15m30s is `[75:30]`.

use std::{
    fmt,
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, atomic::AtomicBool},
};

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
    /// The meeting is Local-Only and this can never leave the Mac for it, not even once.
    /// The UI must not offer an override.
    #[error("{0}")]
    PrivacyLocked(String),
    /// The meeting file changed in another app since the UI last read it. Nothing was written;
    /// the UI offers to reload the file or keep its own text.
    #[error("{0}")]
    Conflict(String),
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

/// Whether a meeting is a full meeting or a quick microphone-only voice memo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeetingKind {
    #[default]
    Meeting,
    VoiceMemo,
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
    /// Recorded or imported in Local-Only mode. Fixed when the meeting is created; such a
    /// meeting is never sent to a webhook and is hidden from MCP clients unless allowed.
    pub local_only: bool,
    /// The Space it belongs to: the folder of its file, relative to the vault, with `/` between
    /// parts. Empty for a meeting in the vault folder itself.
    pub space: String,
    pub audio_layout: AudioLayout,
    /// Full meeting (default) or quick microphone-only voice memo.
    #[serde(default)]
    pub kind: MeetingKind,
}

/// What a meeting's audio file holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioLayout {
    /// An imported file: everyone together.
    #[default]
    Mixed,
    /// A recording: `Me` on the left, `Others` on the right.
    MeOthers,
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
    /// One entry per line of `enhanced_notes` (as `str::lines` splits them): who wrote it. Empty
    /// when that is not known, as for notes enhanced before this was recorded.
    pub enhanced_origins: Vec<LineOrigin>,
}

/// Who a line of the enhanced notes comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LineOrigin {
    /// Keeps the user's own words from their raw notes.
    User,
    /// Added by the language model from the transcript.
    Ai,
    /// A heading, a blank line or a divider.
    Neutral,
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

/// Which local speech-to-text engine to use in Local-Only mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalSttEngine {
    /// A downloaded whisper.cpp model.
    #[default]
    Whisper,
    /// Apple's on-device `SpeechAnalyzer` / `SpeechTranscriber` (macOS 26+).
    AppleSpeech,
}

/// Whether Apple Speech can transcribe for a language on this Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppleSpeechAvailability {
    Ready,
    /// The language is supported but its model asset has not been installed yet.
    AssetRequired,
    /// Apple Speech needs macOS 26 or later.
    RequiresMacos26,
    Unavailable,
}

/// The result of checking Apple Speech availability for a language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppleSpeechStatus {
    pub availability: AppleSpeechAvailability,
    pub message: String,
    pub installed_locales: u32,
    pub locale_installed: bool,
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
    /// Which local speech-to-text engine Local-Only mode uses.
    #[serde(default)]
    pub local_stt_engine: LocalSttEngine,
    pub embedding_provider: EmbeddingProviderKind,
    pub embedding_base_url: Option<String>,
    pub embedding_model: String,
    /// Lets MCP clients on this Mac read Local-Only meetings. Off unless the user turns it on.
    #[serde(default)]
    pub mcp_allow_local_only: bool,
    #[serde(default)]
    pub voice_strictness: VoiceStrictness,
    /// Shows the live co-pilot rail while recording and runs its local recall. Off by default.
    #[serde(default)]
    pub copilot_enabled: bool,
    /// Shows the menu bar item. On unless the user turns it off.
    #[serde(default = "default_on")]
    pub tray_enabled: bool,
    /// Closing the window hides it while the menu bar item keeps the app running. Off by
    /// default, and honoured only while `tray_enabled`: see [`Settings::closes_to_tray`].
    #[serde(default)]
    pub keep_running_in_tray: bool,
    /// Offers to record when another app starts using the microphone. Reads only whether the
    /// microphone is in use, and never starts a recording by itself.
    #[serde(default = "default_on")]
    pub meeting_detection_enabled: bool,
    /// Starts and stops a recording from any app. `None`, the default, registers nothing.
    #[serde(default)]
    pub global_hotkey: Option<HotkeyPreset>,
    /// A code from [`STT_LANGUAGES`]. `None` detects the language.
    #[serde(default)]
    pub stt_language: Option<String>,
    /// Keeps the Mac's speakers, heard by the microphone, out of the `Me` transcript. For calls
    /// without headphones. Never changes the recording. Off by default.
    #[serde(default)]
    pub echo_suppression: bool,
    /// What "Copy Disclosure Notice" copies.
    #[serde(default = "default_disclosure_notice")]
    pub disclosure_notice: String,
    /// Imports new audio files from `inbox_path` by itself. Off by default.
    #[serde(default)]
    pub inbox_enabled: bool,
    #[serde(default)]
    pub inbox_path: Option<String>,
    /// The Space inbox meetings go to. Empty for the vault folder itself.
    #[serde(default)]
    pub inbox_space: String,
    /// Makes every inbox meeting Local-Only. Off follows the app's privacy mode.
    #[serde(default)]
    pub inbox_local_only: bool,
    #[serde(default)]
    pub inbox_after_import: InboxAfterImport,
    /// The Space quick voice memos go to. Empty for the vault folder itself.
    #[serde(default)]
    pub voice_memo_space: String,
    /// Opt-in local Voice Typing. Off by default; nothing registers while off.
    #[serde(default)]
    pub voice_typing_enabled: bool,
    /// Global shortcut for Voice Typing. `None`, the default, registers nothing.
    #[serde(default)]
    pub voice_typing_hotkey: Option<VoiceTypingHotkey>,
    /// Toggle to start/stop, or hold to talk while pressed.
    #[serde(default)]
    pub voice_typing_mode: VoiceTypingMode,
    /// Local engine for Voice Typing. `None` follows `local_stt_engine`.
    #[serde(default)]
    pub voice_typing_engine: Option<LocalSttEngine>,
}

fn default_on() -> bool {
    true
}

fn default_disclosure_notice() -> String {
    DEFAULT_DISCLOSURE_NOTICE.to_owned()
}

pub const DEFAULT_DISCLOSURE_NOTICE: &str =
    "I'm using a local AI note taker for this call. Let me know if you'd prefer I turn it off.";
pub const DISCLOSURE_NOTICE_MAX_CHARS: usize = 500;

/// The languages on offer, by ISO 639-1 code. Both Deepgram Nova-3 and Whisper know each of them.
pub const STT_LANGUAGES: [&str; 32] = [
    "en", "es", "fr", "de", "it", "pt", "nl", "sv", "da", "no", "fi", "pl", "cs", "sk", "hu", "ro",
    "bg", "el", "uk", "ru", "tr", "ar", "he", "hi", "bn", "ta", "id", "vi", "th", "zh", "ja", "ko",
];

/// What happens to a file in the Audio Inbox once it is imported. It is never deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InboxAfterImport {
    #[default]
    Leave,
    /// Into `Imported/` beside it, under a free name.
    MoveToImported,
}

impl Settings {
    /// Closing the window keeps the app running only while there is a menu bar item to bring
    /// it back, so a closed window can never leave the user without a way to quit.
    pub fn closes_to_tray(&self) -> bool {
        self.tray_enabled && self.keep_running_in_tray
    }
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
            local_stt_engine: LocalSttEngine::Whisper,
            embedding_provider: EmbeddingProviderKind::None,
            embedding_base_url: None,
            embedding_model: String::new(),
            mcp_allow_local_only: false,
            voice_strictness: VoiceStrictness::Balanced,
            copilot_enabled: false,
            tray_enabled: true,
            keep_running_in_tray: false,
            meeting_detection_enabled: true,
            global_hotkey: None,
            stt_language: None,
            echo_suppression: false,
            disclosure_notice: default_disclosure_notice(),
            inbox_enabled: false,
            inbox_path: None,
            inbox_space: String::new(),
            inbox_local_only: false,
            inbox_after_import: InboxAfterImport::Leave,
            voice_memo_space: String::new(),
            voice_typing_enabled: false,
            voice_typing_hotkey: None,
            voice_typing_mode: VoiceTypingMode::Toggle,
            voice_typing_engine: None,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretsStatus {
    pub deepgram: bool,
    pub anthropic: bool,
    pub openai_compatible: bool,
    pub embeddings: bool,
}

// ------------------------------------------------------------- permissions

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
    Accessibility,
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

/// How capture runs: a full meeting with system audio, or a microphone-only voice memo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CaptureMode {
    #[default]
    Meeting,
    MicOnly,
}

pub struct CaptureConfig {
    /// Where to write the stereo AAC `.m4a`: left is `Me`, right is `Others`.
    pub recording_path: PathBuf,
    /// The speaker-bleed gate, read while recording so it can be switched mid-call. It changes
    /// only the `mic_frames`, never the recording or the level meter.
    pub echo_suppression: Arc<AtomicBool>,
    /// Full meeting or microphone-only voice memo.
    pub mode: CaptureMode,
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
    pub hints: SttHints,
}

/// What helps speech recognition, for any provider. Glossary terms may only go where the audio
/// itself may go.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SttHints {
    /// A code from [`STT_LANGUAGES`]. `None` detects the language.
    pub language: Option<String>,
    /// Glossary terms, most important first. Each provider takes as many as it safely can.
    pub terms: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SttBatchRequest {
    /// `None` for a provider that runs on this Mac.
    pub api_key: Option<ApiKey>,
    pub model: String,
    pub audio_path: PathBuf,
    pub hints: SttHints,
    /// `MeOthers` keeps the two tracks of a recording apart; `Mixed` puts all speech on `Others`.
    pub layout: AudioLayout,
    /// With `MeOthers`, for a provider that reads the audio itself: run the speaker-bleed gate
    /// over the two channels first.
    pub echo_suppression: bool,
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

    /// Transcribe a finished file. Every segment returned is final, ordered by `start_ms`, and on
    /// track `Others` unless the request's `layout` is `MeOthers`.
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

/// Filters for the cross-meeting Commitments Hub.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct CommitmentHubFilter {
    pub status: Option<CommitmentStatus>,
    pub space: Option<String>,
    pub owner: Option<String>,
    pub query: Option<String>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// One commitment in the cross-meeting hub, with its meeting metadata for context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommitmentHubItem {
    pub id: String,
    pub meeting_id: String,
    pub meeting_title: String,
    pub meeting_created_at: String,
    pub meeting_space: String,
    pub meeting_local_only: bool,
    pub meeting_has_audio: bool,
    pub owner: Option<String>,
    pub text: String,
    pub status: CommitmentStatus,
    pub due_hint: Option<String>,
    pub timestamp_ms: Option<i64>,
    pub created_at: String,
}

/// One page of the Commitments Hub, with totals across every matching commitment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommitmentHubPage {
    pub items: Vec<CommitmentHubItem>,
    pub total: u32,
    pub open_count: u32,
    pub done_count: u32,
    pub owners: Vec<String>,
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

/// How alike two stretches of speech must sound to be one person (Settings → People).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceStrictness {
    /// Fewer wrong merges and names; one person may be split in two.
    Strict,
    /// The Phase 2 behaviour.
    #[default]
    Balanced,
    /// Fewer split voices; more suggestions to confirm or dismiss.
    Relaxed,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceThresholds {
    /// Grouping inside one meeting: stretches at or above this are one voice.
    pub same_voice: f32,
    /// Matching a stored voiceprint: named without asking (with `VOICE_MIN_LEAD`).
    pub auto: f32,
    /// Matching a stored voiceprint: suggested for a yes or no.
    pub suggest: f32,
}

impl VoiceStrictness {
    /// Strict and Relaxed move every threshold by 0.06 from Balanced.
    pub const fn thresholds(self) -> VoiceThresholds {
        match self {
            Self::Strict => VoiceThresholds {
                same_voice: 0.74,
                auto: 0.84,
                suggest: 0.71,
            },
            Self::Balanced => VoiceThresholds {
                same_voice: 0.68,
                auto: VOICE_AUTO_THRESHOLD,
                suggest: VOICE_SUGGEST_THRESHOLD,
            },
            Self::Relaxed => VoiceThresholds {
                same_voice: 0.62,
                auto: 0.72,
                suggest: 0.59,
            },
        }
    }
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// The service of `join_url`, so the UI can offer "Join & Record".
    #[serde(default)]
    pub join_service: Option<JoinService>,
    /// The checked `https://` address that joins the call. Opened from Rust only. Never sent to
    /// the UI, never stored, never served over MCP: it often holds a passcode.
    #[serde(skip)]
    pub join_url: Option<String>,
    /// The event's own notes, used only to seed the co-pilot agenda and to find `join_url`. Never
    /// sent to the UI, never stored, never served over MCP: they often hold dial-in codes.
    #[serde(skip)]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JoinService {
    Zoom,
    GoogleMeet,
    Teams,
    Webex,
}

/// The next day of events as the app last read them. The MCP server reads this instead of
/// EventKit. Internal: not sent over IPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarCache {
    pub events: Vec<CalendarEvent>,
    pub fetched_at: String,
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

// ------------------------------------------------------------------ recipes

/// Ids of the built-in recipes start with this. They are defined in code, never stored,
/// and cannot be edited or deleted.
pub const BUILT_IN_RECIPE_PREFIX: &str = "builtin:";
pub const RECIPE_NAME_MAX_CHARS: usize = 80;
pub const RECIPE_INSTRUCTIONS_MAX_CHARS: usize = 4_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecipeFormat {
    Markdown,
    PlainText,
    /// One JSON value, checked before the run is saved.
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Recipe {
    pub id: String,
    pub name: String,
    /// What to write. The app adds the grounding rules and the citation format itself.
    pub instructions: String,
    pub output_format: RecipeFormat,
    pub built_in: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RecipeDraft {
    pub name: String,
    pub instructions: String,
    pub output_format: RecipeFormat,
}

/// A saved output. Running a recipe never changes the meeting's raw or enhanced notes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecipeRun {
    pub id: String,
    pub meeting_id: String,
    pub recipe_id: String,
    /// The recipe's name when it ran.
    pub recipe_name: String,
    pub output_format: RecipeFormat,
    /// `[MM:SS]` citations point into this meeting's transcript; any others were removed.
    pub output: String,
    pub llm_provider: LlmProviderKind,
    pub llm_model: String,
    pub created_at: String,
}

/// What a finished run stores. Internal: not sent over IPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRecipeRun {
    pub meeting_id: String,
    pub recipe_id: String,
    pub recipe_name: String,
    pub output_format: RecipeFormat,
    pub output: String,
    pub llm_provider: LlmProviderKind,
    pub llm_model: String,
}

// ----------------------------------------------------------------- webhooks

/// `v1=` followed by the lowercase hex HMAC-SHA256 of `"{timestamp}.{body}"`.
pub const WEBHOOK_SIGNATURE_HEADER: &str = "X-AINotetaker-Signature";
/// Unix seconds when the request was signed. Receivers should reject old ones.
pub const WEBHOOK_TIMESTAMP_HEADER: &str = "X-AINotetaker-Timestamp";
/// The [`WebhookEvent`] name, for example `meeting.enhanced`.
pub const WEBHOOK_EVENT_HEADER: &str = "X-AINotetaker-Event";

/// The payload sent. Every delivery also carries its id, trigger and send time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WebhookEvent {
    /// The meeting, its enhanced notes and its open commitments.
    #[serde(rename = "meeting.enhanced")]
    MeetingEnhanced,
    /// The meeting, one recipe output and the open commitments.
    #[serde(rename = "recipe.completed")]
    RecipeCompleted,
    /// "Send Test Payload". Carries no meeting content. Cannot be subscribed to.
    #[serde(rename = "test")]
    Test,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookTrigger {
    /// Sent because the webhook subscribes to the event.
    Automatic,
    /// Sent by the user, as a send, a test or a retry.
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    /// Being sent, or waiting for a retry.
    Pending,
    /// The receiver answered 2xx.
    Delivered,
    Failed,
    /// Privacy stopped it before any request was made.
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Webhook {
    pub id: String,
    pub name: String,
    /// HTTPS, or HTTP to 127.0.0.1, ::1 or localhost only.
    pub url: String,
    pub enabled: bool,
    /// Sent automatically for these. Manual sends and tests ignore the list.
    pub event_types: Vec<WebhookEvent>,
    /// Extra headers sent with every delivery. Their values stay in the Keychain.
    pub header_names: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// An extra header. `Debug` hides the value: headers usually carry tokens.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct WebhookHeader {
    pub name: String,
    pub value: String,
}

impl fmt::Debug for WebhookHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebhookHeader")
            .field("name", &self.name)
            .field("value", &"redacted")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WebhookDraft {
    pub name: String,
    pub url: String,
    pub enabled: bool,
    pub event_types: Vec<WebhookEvent>,
    /// `None` keeps the saved headers. `Some` replaces all of them; empty removes them.
    pub headers: Option<Vec<WebhookHeader>>,
}

/// Returned only when a webhook is created or its secret rotated: the one time the signing
/// secret reaches the UI. `Debug` hides it.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct WebhookSecret {
    pub webhook: Webhook,
    pub signing_secret: String,
}

impl fmt::Debug for WebhookSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebhookSecret")
            .field("webhook", &self.webhook)
            .field("signing_secret", &"redacted")
            .finish()
    }
}

/// What storage keeps for a webhook, apart from its id, secret and timestamps. Internal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhookFields {
    pub name: String,
    pub url: String,
    pub enabled: bool,
    pub event_types: Vec<WebhookEvent>,
    pub header_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WebhookDelivery {
    pub id: String,
    pub webhook_id: String,
    /// `None` for tests, and after the meeting was deleted.
    pub meeting_id: Option<String>,
    pub recipe_run_id: Option<String>,
    pub event: WebhookEvent,
    pub trigger: WebhookTrigger,
    pub status: DeliveryStatus,
    /// Requests made so far, retries included.
    pub attempts: u32,
    pub response_status: Option<u16>,
    /// Why it failed or was blocked, in words the user can act on. Never a secret.
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// A delivery about to be attempted, or one privacy blocked. Internal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDelivery {
    pub webhook_id: String,
    pub meeting_id: Option<String>,
    pub recipe_run_id: Option<String>,
    pub event: WebhookEvent,
    pub trigger: WebhookTrigger,
    pub status: DeliveryStatus,
    pub error: Option<String>,
}

/// The outcome of an attempt, written over the delivery's previous state. Internal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryUpdate {
    pub status: DeliveryStatus,
    pub attempts: u32,
    pub response_status: Option<u16>,
    pub error: Option<String>,
}

// ----------------------------------------------------------------- co-pilot

/// Prior-context recall runs at most this often, and only after new final transcript.
pub const COPILOT_RECALL_INTERVAL_SECS: u64 = 45;
/// Prior Context cards shown at once.
pub const COPILOT_MAX_CARDS: usize = 2;
pub const AGENDA_ITEM_MAX_CHARS: usize = 200;
/// Items seeded from one calendar event's notes.
pub const AGENDA_SEED_MAX_ITEMS: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgendaSource {
    /// Taken from the calendar event's notes.
    Calendar,
    User,
}

/// Whose agenda: a meeting, or a calendar event before its meeting starts. Starting a
/// recording for the event moves its items to the meeting.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgendaOwner {
    Meeting { meeting_id: String },
    Event { event_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgendaItem {
    pub id: String,
    pub owner: AgendaOwner,
    /// 0-based, in the order shown.
    pub position: u32,
    pub text: String,
    pub checked: bool,
    /// Meeting time when it was checked off, when that happened during the recording.
    pub checked_at_ms: Option<i64>,
    pub source: AgendaSource,
}

/// A final segment seems to cover an unchecked item. The UI shows a pill the user confirms
/// or ignores; nothing is checked off by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgendaSuggestion {
    pub meeting_id: String,
    pub item_id: String,
    pub segment_id: String,
    pub timestamp_ms: i64,
    /// Words the item and the segment share.
    pub matched_terms: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerKind {
    /// Cmd+Shift+D.
    Decision,
    /// Cmd+Shift+A. Creates an open commitment at once.
    Action,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MeetingMarker {
    pub id: String,
    pub meeting_id: String,
    pub kind: MarkerKind,
    pub timestamp_ms: i64,
    pub text: String,
    /// The open commitment an action marker created. Deleting the marker deletes it.
    pub commitment_id: Option<String>,
    pub created_at: String,
}

/// A passage quoted from an earlier meeting. Found by local keyword search; never generated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PriorContextCard {
    /// Shown as `[Meeting Title @ MM:SS]`.
    pub citation: MemoryCitation,
    pub excerpt: String,
    pub matched_terms: Vec<String>,
    /// Attendees that meeting shares with the one being recorded.
    pub shared_attendees: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CopilotContext {
    /// The meeting being recorded.
    pub meeting_id: String,
    /// At most [`COPILOT_MAX_CARDS`], best first. Replaces the cards shown before.
    pub cards: Vec<PriorContextCard>,
}

// ---------------------------------------------------------------------- mcp

/// `ai-notetaker --mcp-stdio` serves MCP over stdin and stdout, and exits when stdin closes.
pub const MCP_STDIO_FLAG: &str = "--mcp-stdio";
/// The key under `mcpServers` in the copied client config.
pub const MCP_SERVER_NAME: &str = "ai-notetaker";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpConfig {
    /// This app's executable: the `command` an MCP client starts.
    pub binary_path: String,
    /// Ready to paste into an MCP client: `{"mcpServers": {"ai-notetaker": {...}}}`.
    pub config_json: String,
}

/// From really starting `--mcp-stdio` and asking it for its tools. Never assumed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpTestResult {
    pub ok: bool,
    pub protocol_version: Option<String>,
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub tools: Vec<String>,
    pub elapsed_ms: u64,
    /// What went wrong, when `ok` is false.
    pub message: Option<String>,
}

// ------------------------------------------------------ menu bar and detection

/// The global shortcuts on offer. Letter keys with modifiers only: they register through
/// Carbon `RegisterEventHotKey`, which needs no Accessibility permission. Media keys would need
/// an event tap, and with it that permission, so none is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyPreset {
    /// ⌃⌥R
    CtrlOptionR,
    /// ⌃⌥⌘R
    CtrlOptionCmdR,
    /// ⌥⇧⌘R
    OptionShiftCmdR,
}

/// How long another app must keep the microphone in use before the app offers to record.
pub const DETECTION_SUSTAIN_MS: u64 = 3_500;
/// A shorter break does not end a stretch of microphone use: calls renegotiate devices.
pub const DETECTION_GAP_MS: u64 = 2_000;
/// No prompt this soon after our own recording stops.
pub const DETECTION_COOLDOWN_MS: u64 = 10_000;
/// "Snooze": no prompt for this long, whatever the microphone does.
pub const DETECTION_SNOOZE_MS: u64 = 30 * 60 * 1_000;
/// A calendar event matches a detection from this long before it starts until it ends.
pub const DETECTION_EVENT_LEAD_MS: i64 = 5 * 60 * 1_000;
/// The menu bar offers one-click recording for an event that starts within this long.
pub const TRAY_START_LEAD_MS: i64 = 30 * 60 * 1_000;

/// Another app is using the microphone: probably a meeting. Shown as a banner that never takes
/// focus, and in the menu bar item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MeetingDetection {
    /// One per stretch of microphone use.
    pub id: String,
    /// When the microphone came into use, RFC 3339 UTC.
    pub started_at: String,
    /// The app using the microphone, when macOS names it. Never guessed.
    pub app_name: Option<String>,
    /// A calendar event in progress or about to start, to record against.
    pub event: Option<CalendarEvent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectionClearReason {
    MicIdle,
    /// A recording started, from anywhere.
    Recording,
    Dismissed,
    Snoozed,
    /// Detection was turned off in Settings.
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DetectionCleared {
    pub id: String,
    pub reason: DetectionClearReason,
}

/// The menu bar item or the global shortcut started or stopped a recording, or could not.
#[derive(Debug, Clone, Serialize)]
pub struct OutsideRecording {
    /// The meeting started or stopped. `None` when nothing happened.
    pub meeting: Option<Meeting>,
    /// Whether a recording is running now.
    pub recording: bool,
    /// Why nothing happened, as the commands would have reported it.
    pub error: Option<AppError>,
}

// ------------------------------------------------------------------ vault sync

/// Quiet time after the last change to a vault file before it is read.
pub const VAULT_DEBOUNCE_MS: u64 = 600;
/// A file that keeps changing is still read this long after its first change.
pub const VAULT_DEBOUNCE_MAX_MS: u64 = 2_000;
/// How long the watcher remembers a file this app wrote, to tell its own writes apart.
pub const SELF_WRITE_TTL_MS: u64 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VaultChange {
    /// Its title or notes were edited in another app.
    Modified,
    /// The file was renamed or moved inside the vault folder; `meeting.vault_path` is new.
    Moved,
    /// The file is gone. The meeting stays, with its transcript; nothing was deleted.
    Missing,
}

/// How often the vault folder is checked, and looked for again while it is gone.
pub const VAULT_CHECK_MS: u64 = 12_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VaultState {
    /// No vault folder is chosen.
    Unset,
    Watching,
    /// The folder is gone, for example on a disk that is not connected. It is looked for again by
    /// itself. Nothing was deleted from the app.
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VaultStatus {
    pub state: VaultState,
}

/// A meeting file was changed by another app and the index has taken it in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VaultMeetingUpdated {
    pub meeting_id: String,
    pub change: VaultChange,
    pub title_changed: bool,
    pub raw_changed: bool,
    pub enhanced_changed: bool,
    /// The meeting as stored after the change.
    pub meeting: Meeting,
}

// ---------------------------------------------------------------------- export

/// Which text of a meeting to copy or export. Always read from the Store, never taken from
/// the UI, so what is copied is what is saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NoteSource {
    Enhanced,
    Raw,
    /// A recipe output of the same meeting.
    RecipeRun {
        run_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyFormat {
    /// For Docs, Slack, Notion and Mail: HTML and plain text together, without citations.
    Rich,
    /// The Markdown as saved, citations included, as plain text.
    Markdown,
}

// ------------------------------------------------------------------- spaces

/// A folder of the vault that holds meetings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Space {
    /// Relative to the vault, with `/` between parts, for example `Clients/Acme`.
    pub path: String,
    /// The last part of `path`.
    pub name: String,
    /// Meetings directly in this folder.
    pub meetings: u32,
    /// Preselected in Recipes for this Space's meetings. `None` when unset, or when that recipe
    /// was deleted.
    pub default_recipe_id: Option<String>,
}

/// Parts a Space's path may have. A meeting file deeper in the vault is not followed.
pub const SPACE_MAX_DEPTH: usize = 8;

/// How a new meeting differs from what Settings say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewMeeting {
    /// `None` or a folder that is gone puts it in the vault folder itself.
    pub space: Option<String>,
    /// Makes it Local-Only even in Cloud Fast. It can never make it less private.
    pub local_only: bool,
    pub audio_layout: AudioLayout,
    /// Full meeting (default) or quick microphone-only voice memo.
    pub kind: MeetingKind,
}

// ----------------------------------------------------------------- glossary

pub const GLOSSARY_MAX_TERMS: usize = 200;
pub const GLOSSARY_TERM_MAX_CHARS: usize = 60;
pub const GLOSSARY_HINT_MAX_CHARS: usize = 120;

/// A name, product or acronym that speech recognition and language models should know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GlossaryTerm {
    pub id: String,
    pub term: String,
    /// What it means or how it sounds. For language models only.
    pub hint: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GlossaryDraft {
    pub term: String,
    pub hint: Option<String>,
}

// ----------------------------------------------------------- transcribe again

/// How to transcribe a meeting's stored audio again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetranscribeOptions {
    pub engine: RetranscribeEngine,
    /// A code from [`STT_LANGUAGES`]. `None` detects the language.
    pub language: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RetranscribeEngine {
    /// Deepgram. Never for a Local-Only meeting.
    Cloud { model: String },
    /// A downloaded Whisper model.
    Local { model: ModelId },
    /// Apple Speech on this Mac (macOS 26+). Never leaves the Mac.
    AppleSpeech,
}

// -------------------------------------------------------------- audio inbox

/// A file must stay the same this long before it is imported.
pub const INBOX_STABLE_MS: u64 = 4_000;
/// How often a missing inbox folder is looked for again.
pub const INBOX_RETRY_MS: u64 = 15_000;
/// The folder imported files move to, inside the inbox folder.
pub const INBOX_IMPORTED_DIR: &str = "Imported";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InboxState {
    /// Turned off in Settings, or no folder chosen.
    Off,
    Watching,
    Importing,
    /// Files wait: for a recording to end, a key, or a local model. `message` says which.
    Waiting,
    /// The folder is gone. It is looked for again by itself.
    FolderMissing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InboxStatus {
    pub state: InboxState,
    /// Files that are ready and not imported yet.
    pub waiting: u32,
    /// Files that were in the folder when the inbox was turned on. They are left alone until
    /// `import_existing_inbox_files`, so that turning it on never uploads a whole folder.
    pub existing: u32,
    pub message: Option<String>,
    /// The latest imports, newest first, at most 10.
    pub recent: Vec<InboxImport>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InboxImportState {
    Importing,
    Imported,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InboxImport {
    /// The file's name, never its path.
    pub file_name: String,
    /// `None` once its meeting was deleted, or when the file could not be read as audio.
    pub meeting_id: Option<String>,
    pub state: InboxImportState,
    pub error: Option<String>,
    pub created_at: String,
}

// ------------------------------------------------------------------ quitting

/// Quitting waits at most this long for the window to save unsaved notes.
pub const QUIT_FLUSH_TIMEOUT_MS: u64 = 1_500;
/// Quitting mid-recording waits at most this long for the last words. macOS ends an app that takes
/// long to quit; the recording is already saved by then and can be transcribed again.
pub const QUIT_TRANSCRIPT_TIMEOUT_MS: u64 = 4_000;

/// The app is about to quit: save what is unsaved, then call `quit_flushed` with this token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QuitFlush {
    pub token: u32,
}

// ------------------------------------------------------------- voice typing

/// Global shortcuts for opt-in Voice Typing. Like [`HotkeyPreset`], letter keys with modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceTypingHotkey {
    /// ⌃⌥D
    CtrlOptionD,
    /// ⌃⌥⌘D
    CtrlOptionCmdD,
    /// ⌥⇧⌘D
    OptionShiftCmdD,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceTypingMode {
    /// Press once to start listening, again to stop.
    #[default]
    Toggle,
    /// Listen only while the shortcut is held down.
    Hold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceTypingState {
    Disabled,
    Idle,
    Listening,
    Transcribing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceTypingHealthStatus {
    Disabled,
    Ready,
    /// Accessibility is not granted, so text goes to the clipboard instead of being pasted.
    ClipboardFallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceTypingHealth {
    pub enabled: bool,
    pub accessibility_granted: bool,
    pub status: VoiceTypingHealthStatus,
    pub engine: LocalSttEngine,
    pub hotkey: Option<VoiceTypingHotkey>,
    pub mode: VoiceTypingMode,
}

impl Default for VoiceTypingHealth {
    fn default() -> Self {
        Self {
            enabled: false,
            accessibility_granted: false,
            status: VoiceTypingHealthStatus::Disabled,
            engine: LocalSttEngine::Whisper,
            hotkey: None,
            mode: VoiceTypingMode::Toggle,
        }
    }
}

/// Payload of `voice-typing-status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VoiceTypingEvent {
    pub state: VoiceTypingState,
    pub pasted: Option<bool>,
    pub clipboard_fallback: bool,
    pub message: Option<String>,
}

// ------------------------------------------------------------------- health

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthPermissions {
    pub microphone: PermissionState,
    pub system_audio: PermissionState,
    pub calendars: PermissionState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDeviceHealth {
    pub default_input: Option<String>,
    pub default_output: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultHealth {
    pub configured: bool,
    pub accessible: bool,
    pub watcher_state: VaultState,
    pub redacted_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxHealth {
    pub enabled: bool,
    pub state: InboxState,
    pub waiting: u32,
    pub existing: u32,
    pub redacted_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpHealth {
    pub install_location_ok: bool,
    pub translocated: bool,
    pub warning: Option<String>,
    pub redacted_binary_path: Option<String>,
    pub allow_local_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthReport {
    pub app_version: String,
    pub macos_version: String,
    pub db_schema_version: i64,
    pub sqlite_integrity_ok: bool,
    pub sqlite_integrity_summary: String,
    pub permissions: HealthPermissions,
    pub audio_devices: AudioDeviceHealth,
    pub vault: VaultHealth,
    pub inbox: InboxHealth,
    pub mcp: McpHealth,
    pub privacy_mode: PrivacyMode,
    pub local_stt_engine: LocalSttEngine,
    pub apple_speech: AppleSpeechStatus,
    pub installed_models: Vec<ModelId>,
    pub secrets_configured: SecretsStatus,
    pub generated_at: String,
    #[serde(default)]
    pub voice_typing: VoiceTypingHealth,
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
    /// Payload: [`super::CopilotContext`].
    pub const COPILOT_CONTEXT: &str = "copilot-context";
    /// Payload: [`super::AgendaSuggestion`].
    pub const AGENDA_SUGGESTION: &str = "agenda-suggestion";
    /// Payload: [`super::WebhookDelivery`], each time a delivery changes.
    pub const WEBHOOK_DELIVERY: &str = "webhook-delivery";
    /// Payload: [`super::MeetingDetection`].
    pub const MEETING_DETECTED: &str = "meeting-detected";
    /// Payload: [`super::DetectionCleared`].
    pub const MEETING_DETECTION_CLEARED: &str = "meeting-detection-cleared";
    /// Payload: [`super::VaultMeetingUpdated`].
    pub const VAULT_MEETING_UPDATED: &str = "vault-meeting-updated";
    /// Payload: [`super::OutsideRecording`].
    pub const RECORDING_CHANGED_OUTSIDE: &str = "recording-changed-outside";
    /// Payload: [`super::VaultStatus`], when the vault folder goes away or comes back.
    pub const VAULT_STATUS: &str = "vault-status";
    /// Payload: [`super::QuitFlush`].
    pub const FLUSH_BEFORE_QUIT: &str = "flush-before-quit";
    /// Payload: [`super::InboxStatus`], each time it changes.
    pub const INBOX_STATUS: &str = "inbox-status";
    /// Payload: the new [`super::Meeting`]. The Audio Inbox made it; nothing opens it.
    pub const MEETING_ADDED: &str = "meeting-added";
    /// No payload. The folders of the vault, or what is in them, changed outside the window.
    pub const SPACES_CHANGED: &str = "spaces-changed";
    /// Payload: [`super::VoiceTypingEvent`].
    pub const VOICE_TYPING_STATUS: &str = "voice-typing-status";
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
    fn phase3_names_match_the_typescript_contract() {
        let name = |value: serde_json::Value| value.as_str().unwrap().to_owned();
        assert_eq!(
            name(serde_json::to_value(WebhookEvent::MeetingEnhanced).unwrap()),
            "meeting.enhanced"
        );
        assert_eq!(
            name(serde_json::to_value(WebhookEvent::RecipeCompleted).unwrap()),
            "recipe.completed"
        );
        assert_eq!(
            name(serde_json::to_value(RecipeFormat::PlainText).unwrap()),
            "plain_text"
        );
        assert_eq!(
            name(serde_json::to_value(VoiceStrictness::Relaxed).unwrap()),
            "relaxed"
        );
        let owner = serde_json::to_value(AgendaOwner::Event {
            event_id: "e1".into(),
        })
        .unwrap();
        assert_eq!(
            owner,
            serde_json::json!({"kind": "event", "event_id": "e1"})
        );
        let json = serde_json::to_value(AppError::PrivacyLocked("no".into())).unwrap();
        assert_eq!(json["kind"], "privacy_locked");
        let json = serde_json::to_value(AppError::Conflict("changed".into())).unwrap();
        assert_eq!(json["kind"], "conflict");
    }

    #[test]
    fn voice_presets_move_every_threshold_together() {
        let balanced = VoiceStrictness::default().thresholds();
        assert_eq!(VoiceStrictness::default(), VoiceStrictness::Balanced);
        assert_eq!(balanced.same_voice, 0.68);
        assert_eq!(balanced.auto, VOICE_AUTO_THRESHOLD);
        assert_eq!(balanced.suggest, VOICE_SUGGEST_THRESHOLD);
        let strict = VoiceStrictness::Strict.thresholds();
        let relaxed = VoiceStrictness::Relaxed.thresholds();
        assert_eq!(strict.same_voice, 0.74);
        assert_eq!(relaxed.same_voice, 0.62);
        for (high, low) in [(strict, balanced), (balanced, relaxed)] {
            for (a, b) in [
                (high.same_voice, low.same_voice),
                (high.auto, low.auto),
                (high.suggest, low.suggest),
            ] {
                assert!((a - b - 0.06).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn webhook_secrets_never_reach_debug_output() {
        let header = WebhookHeader {
            name: "Authorization".into(),
            value: "Bearer hidden-token".into(),
        };
        assert!(!format!("{header:?}").contains("hidden-token"));
    }

    #[test]
    fn calendar_notes_are_never_serialized() {
        let event = CalendarEvent {
            id: "e".into(),
            series_id: None,
            title: "Sync".into(),
            starts_at: "2026-12-24T10:00:00Z".into(),
            ends_at: "2026-12-24T10:30:00Z".into(),
            calendar_name: "Work".into(),
            attendees: Vec::new(),
            join_service: Some(JoinService::Zoom),
            join_url: Some("https://zoom.us/j/1?pwd=hidden".into()),
            notes: Some("PIN 1234".into()),
        };
        let json = serde_json::to_string(&event).unwrap();
        assert!(!json.contains("PIN"));
        assert!(!json.contains("hidden") && !json.contains("zoom.us"));
        let back: CalendarEvent = serde_json::from_str(&json).unwrap();
        assert_eq!(back.notes, None);
        assert_eq!(back.join_url, None);
        assert_eq!(back.join_service, Some(JoinService::Zoom));
        // A cache written before Phase 4.
        let old = json.replace(",\"join_service\":\"zoom\"", "");
        assert!(!old.contains("join_service"));
        let back: CalendarEvent = serde_json::from_str(&old).unwrap();
        assert_eq!(back.join_service, None);
    }

    #[test]
    fn phase35_names_match_the_typescript_contract() {
        let source = serde_json::to_value(NoteSource::RecipeRun {
            run_id: "r1".into(),
        })
        .unwrap();
        assert_eq!(source["kind"], "recipe_run");
        assert_eq!(source["run_id"], "r1");
        assert_eq!(
            serde_json::from_str::<NoteSource>(r#"{"kind":"enhanced"}"#).unwrap(),
            NoteSource::Enhanced
        );
        assert_eq!(
            serde_json::to_string(&HotkeyPreset::OptionShiftCmdR).unwrap(),
            "\"option_shift_cmd_r\""
        );
        assert_eq!(
            serde_json::to_string(&CopyFormat::Rich).unwrap(),
            "\"rich\""
        );
        assert_eq!(
            serde_json::to_string(&DetectionClearReason::MicIdle).unwrap(),
            "\"mic_idle\""
        );
    }

    #[test]
    fn settings_from_an_older_ui_keep_the_new_defaults() {
        let mut json = serde_json::to_value(Settings::default()).unwrap();
        let object = json.as_object_mut().unwrap();
        for key in [
            "tray_enabled",
            "keep_running_in_tray",
            "meeting_detection_enabled",
            "global_hotkey",
            "stt_language",
            "echo_suppression",
            "disclosure_notice",
            "inbox_enabled",
            "inbox_path",
            "inbox_space",
            "inbox_local_only",
            "inbox_after_import",
            "local_stt_engine",
            "voice_memo_space",
            "voice_typing_enabled",
            "voice_typing_hotkey",
            "voice_typing_mode",
            "voice_typing_engine",
        ] {
            object.remove(key);
        }
        let settings: Settings = serde_json::from_value(json).unwrap();
        assert!(settings.tray_enabled);
        assert!(!settings.keep_running_in_tray);
        assert!(settings.meeting_detection_enabled);
        assert_eq!(settings.global_hotkey, None);
        assert_eq!(settings, Settings::default());
        assert!(!settings.echo_suppression && !settings.inbox_enabled);
        assert_eq!(settings.local_stt_engine, LocalSttEngine::Whisper);
        assert_eq!(settings.voice_memo_space, "");
        assert!(!settings.voice_typing_enabled);
        assert_eq!(settings.voice_typing_hotkey, None);
        assert_eq!(settings.voice_typing_mode, VoiceTypingMode::Toggle);
        assert_eq!(settings.voice_typing_engine, None);
    }

    #[test]
    fn phase4_names_match_the_typescript_contract() {
        let options: RetranscribeOptions = serde_json::from_str(
            r#"{"engine":{"kind":"local","model":"whisper_base"},"language":null}"#,
        )
        .unwrap();
        assert_eq!(
            options.engine,
            RetranscribeEngine::Local {
                model: ModelId::WhisperBase
            }
        );
        let name = |value: serde_json::Value| value.as_str().unwrap().to_owned();
        for (value, expected) in [
            (serde_json::to_value(AudioLayout::MeOthers), "me_others"),
            (serde_json::to_value(LineOrigin::Neutral), "neutral"),
            (
                serde_json::to_value(InboxAfterImport::MoveToImported),
                "move_to_imported",
            ),
            (
                serde_json::to_value(InboxState::FolderMissing),
                "folder_missing",
            ),
            (serde_json::to_value(JoinService::GoogleMeet), "google_meet"),
            (serde_json::to_value(VaultState::Missing), "missing"),
        ] {
            assert_eq!(name(value.unwrap()), expected);
        }
    }

    #[test]
    fn phase5_names_match_the_typescript_contract() {
        let name = |value: serde_json::Value| value.as_str().unwrap().to_owned();
        assert_eq!(
            name(serde_json::to_value(LocalSttEngine::AppleSpeech).unwrap()),
            "apple_speech"
        );
        assert_eq!(
            name(serde_json::to_value(AppleSpeechAvailability::RequiresMacos26).unwrap()),
            "requires_macos26"
        );
        assert_eq!(
            name(serde_json::to_value(AppleSpeechAvailability::AssetRequired).unwrap()),
            "asset_required"
        );
        assert_eq!(
            serde_json::to_value(RetranscribeEngine::AppleSpeech).unwrap(),
            serde_json::json!({"kind": "apple_speech"})
        );
    }

    #[test]
    fn phase6_names_match_the_typescript_contract() {
        let name = |value: serde_json::Value| value.as_str().unwrap().to_owned();
        for (value, expected) in [
            (serde_json::to_value(MeetingKind::Meeting), "meeting"),
            (serde_json::to_value(MeetingKind::VoiceMemo), "voice_memo"),
            (
                serde_json::to_value(VoiceTypingHotkey::CtrlOptionD),
                "ctrl_option_d",
            ),
            (
                serde_json::to_value(VoiceTypingHotkey::CtrlOptionCmdD),
                "ctrl_option_cmd_d",
            ),
            (
                serde_json::to_value(VoiceTypingHotkey::OptionShiftCmdD),
                "option_shift_cmd_d",
            ),
            (serde_json::to_value(VoiceTypingMode::Toggle), "toggle"),
            (serde_json::to_value(VoiceTypingMode::Hold), "hold"),
            (serde_json::to_value(VoiceTypingState::Disabled), "disabled"),
            (serde_json::to_value(VoiceTypingState::Idle), "idle"),
            (
                serde_json::to_value(VoiceTypingState::Listening),
                "listening",
            ),
            (
                serde_json::to_value(VoiceTypingState::Transcribing),
                "transcribing",
            ),
            (
                serde_json::to_value(VoiceTypingHealthStatus::Disabled),
                "disabled",
            ),
            (
                serde_json::to_value(VoiceTypingHealthStatus::Ready),
                "ready",
            ),
            (
                serde_json::to_value(VoiceTypingHealthStatus::ClipboardFallback),
                "clipboard_fallback",
            ),
        ] {
            assert_eq!(name(value.unwrap()), expected);
        }
        assert_eq!(event::VOICE_TYPING_STATUS, "voice-typing-status");
        let pane: PrivacyPane = serde_json::from_str("\"accessibility\"").unwrap();
        assert_eq!(pane, PrivacyPane::Accessibility);
        // Older meeting JSON without `kind` reads as a full meeting.
        let mut meeting = serde_json::to_value(Meeting {
            id: "m1".into(),
            title: "Sync".into(),
            created_at: "2026-12-25T09:00:00Z".into(),
            duration_sec: 60,
            audio_path: None,
            audio_expires_at: None,
            status: MeetingStatus::Ready,
            vault_path: "/vault/m1.md".into(),
            local_only: false,
            space: String::new(),
            audio_layout: AudioLayout::Mixed,
            kind: MeetingKind::VoiceMemo,
        })
        .unwrap();
        assert_eq!(meeting["kind"], "voice_memo");
        meeting.as_object_mut().unwrap().remove("kind");
        let parsed: Meeting = serde_json::from_value(meeting).unwrap();
        assert_eq!(parsed.kind, MeetingKind::Meeting);
    }

    #[test]
    fn languages_are_listed_once_as_two_letter_codes() {
        let mut seen = std::collections::HashSet::new();
        for code in STT_LANGUAGES {
            assert!(code.len() == 2 && code.bytes().all(|b| b.is_ascii_lowercase()));
            assert!(seen.insert(code), "{code}");
        }
    }

    #[test]
    fn closing_never_hides_the_app_without_a_menu_bar_item() {
        let mut settings = Settings {
            keep_running_in_tray: true,
            ..Settings::default()
        };
        assert!(settings.closes_to_tray());
        settings.tray_enabled = false;
        assert!(!settings.closes_to_tray());
    }

    #[test]
    fn retention_names_match_the_typescript_contract() {
        let json = serde_json::to_string(&AudioRetention::Days14).unwrap();
        assert_eq!(json, "\"days_14\"");
    }
}
