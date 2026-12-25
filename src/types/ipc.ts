/**
 * The IPC contract. Mirrors `src-tauri/src/contracts.rs` and `commands.rs`.
 *
 * Owned by the architect: workers treat this file as read-only. Every call to the
 * backend goes through `api` and `on`; nothing else imports `invoke` or `listen`.
 *
 * - Times inside a meeting are milliseconds since recording started.
 * - Calendar times are RFC 3339 UTC strings.
 * - Citations are `[MM:SS]`. Minutes are not capped at 59: 1h15m30s is `[75:30]`.
 */
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

/** Replay starts this long before the cited moment. */
export const REPLAY_LEAD_IN_MS = 2000;
/** Search snippets wrap each match in these characters. They never contain HTML. */
export const MATCH_START = "\uE000";
export const MATCH_END = "\uE001";

export type Track = "me" | "others";
export type MeetingStatus = "recording" | "processing" | "ready" | "failed";
/** "meeting" is a full meeting; "voice_memo" is a quick microphone-only memo. */
export type MeetingKind = "meeting" | "voice_memo";

export interface Meeting {
  id: string;
  title: string;
  created_at: string;
  duration_sec: number;
  /** Absolute path of the local recording; null once purged. */
  audio_path: string | null;
  audio_expires_at: string | null;
  status: MeetingStatus;
  vault_path: string;
  /**
   * Recorded or imported in Local-Only mode; fixed at creation. Never sent to a webhook
   * (the UI disables sending), and hidden from MCP clients unless Settings allows it.
   */
  local_only: boolean;
  /** Its Space: a folder relative to the vault, such as "Clients/Acme". "" for the vault itself. */
  space: string;
  /** "me_others" for a recording, where the two sides are kept apart; "mixed" for an import. */
  audio_layout: "mixed" | "me_others";
  /** Full meeting (default when absent) or quick microphone-only voice memo. */
  kind?: MeetingKind;
}

export interface TranscriptSegment {
  id: string;
  meeting_id: string;
  track: Track;
  /** "Me", "Others", or "Speaker N". */
  speaker_label: string;
  start_ms: number;
  end_ms: number;
  text: string;
  /**
   * Interim segments carry a fixed id per track ("interim-me", "interim-others"). Each
   * replaces the last, and the next final segment on that track clears it.
   */
  is_final: boolean;
}

export interface AnchorDraft {
  /** 0-based line in the raw notes. */
  line_index: number;
  timestamp_ms: number;
}

export interface NoteAnchor extends AnchorDraft {
  id: string;
  meeting_id: string;
}

export interface MeetingDetail {
  meeting: Meeting;
  raw_notes: string;
  enhanced_notes: string | null;
  segments: TranscriptSegment[];
  anchors: NoteAnchor[];
  /** Who each speaker_label is, where known. The transcript keeps its own labels. */
  speakers: MeetingSpeaker[];
  attendees: Attendee[];
  /**
   * One entry per line of `enhanced_notes`: "user" keeps the user's own words, "ai" was added from
   * the transcript, "neutral" is a heading, blank line or divider. Empty when that is not known.
   */
  enhanced_origins: LineOrigin[];
}

export type LineOrigin = "user" | "ai" | "neutral";

export interface SearchHit {
  meeting_id: string;
  meeting_title: string;
  created_at: string;
  source: "title" | "notes" | "transcript";
  snippet: string;
  start_ms: number | null;
}

export type LlmProviderKind = "anthropic" | "openai_compatible" | "ollama";
export type AudioRetention = "days_7" | "days_14" | "days_30" | "after_enhancement";

export interface Settings {
  vault_path: string | null;
  stt_model: string;
  llm_provider: LlmProviderKind;
  llm_base_url: string | null;
  llm_model: string;
  audio_retention: AudioRetention;
  privacy_mode: PrivacyMode;
  whisper_model: Exclude<ModelId, "voice_embedding">;
  embedding_provider: EmbeddingProviderKind;
  embedding_base_url: string | null;
  embedding_model: string;
  /** "Allow local MCP access to Local-Only meetings". Off by default. */
  mcp_allow_local_only: boolean;
  voice_strictness: VoiceStrictness;
  /** Shows the co-pilot rail while recording and runs its local recall. Off by default. */
  copilot_enabled: boolean;
  /** Settings → General. The menu bar item. On by default. */
  tray_enabled: boolean;
  /**
   * Closing the window hides it while the menu bar item keeps the app running. Off by
   * default. Only honoured while `tray_enabled`; show it disabled otherwise.
   */
  keep_running_in_tray: boolean;
  /** Offers to record when another app uses the microphone. Never records by itself. On by default. */
  meeting_detection_enabled: boolean;
  /** Start and stop from any app. `null`, the default, registers nothing. */
  global_hotkey: HotkeyPreset | null;
  /** Settings → Transcription. A key of STT_LANGUAGE_LABELS; `null` detects the language. */
  stt_language: SttLanguage | null;
  /** "Speaker-bleed suppression (no headphones)". Off by default. Never changes the recording. */
  echo_suppression: boolean;
  /** Settings → General. What "Copy Disclosure Notice" copies. Blank restores the default. */
  disclosure_notice: string;
  /** Settings → General. Imports new audio files from `inbox_path` by itself. Off by default. */
  inbox_enabled: boolean;
  /** Must lie outside the vault. A folder that is gone for a while is accepted. */
  inbox_path: string | null;
  /** The Space inbox meetings go to. "" for the vault folder itself. */
  inbox_space: string;
  /** Makes every inbox meeting Local-Only. Off follows `privacy_mode`. */
  inbox_local_only: boolean;
  /** Files are never deleted: they stay, or move to "Imported" inside the inbox folder. */
  inbox_after_import: "leave" | "move_to_imported";
  /** Settings → Transcription. Which local engine Local-Only mode uses. Optional for older fixtures. */
  local_stt_engine?: LocalSttEngine;
  /** Settings → Voice Memos. The Space quick voice memos go to. "" for the vault folder itself. */
  voice_memo_space?: string;
  /** Settings → Voice Typing. Off by default; nothing registers while off. */
  voice_typing_enabled?: boolean;
  /** Settings → Voice Typing. `null`, the default, registers nothing. */
  voice_typing_hotkey?: VoiceTypingHotkey | null;
  /** Settings → Voice Typing. Toggle to start/stop, or hold to talk while pressed. */
  voice_typing_mode?: VoiceTypingMode;
  /** Settings → Voice Typing. `null` follows `local_stt_engine`. */
  voice_typing_engine?: LocalSttEngine | null;
}

export const DISCLOSURE_NOTICE_MAX_CHARS = 500;

export type SttLanguage = keyof typeof STT_LANGUAGE_LABELS;
/** The languages on offer. Both Deepgram and Whisper know each of them. */
export const STT_LANGUAGE_LABELS = {
  en: "English",
  es: "Spanish",
  fr: "French",
  de: "German",
  it: "Italian",
  pt: "Portuguese",
  nl: "Dutch",
  sv: "Swedish",
  da: "Danish",
  no: "Norwegian",
  fi: "Finnish",
  pl: "Polish",
  cs: "Czech",
  sk: "Slovak",
  hu: "Hungarian",
  ro: "Romanian",
  bg: "Bulgarian",
  el: "Greek",
  uk: "Ukrainian",
  ru: "Russian",
  tr: "Turkish",
  ar: "Arabic",
  he: "Hebrew",
  hi: "Hindi",
  bn: "Bengali",
  ta: "Tamil",
  id: "Indonesian",
  vi: "Vietnamese",
  th: "Thai",
  zh: "Chinese",
  ja: "Japanese",
  ko: "Korean",
} as const;

/** Letter keys with modifiers only: no Accessibility permission is ever needed. */
export type HotkeyPreset = "ctrl_option_r" | "ctrl_option_cmd_r" | "option_shift_cmd_r";
export const HOTKEY_PRESET_LABELS: Record<HotkeyPreset, string> = {
  ctrl_option_r: "⌃⌥R",
  ctrl_option_cmd_r: "⌃⌥⌘R",
  option_shift_cmd_r: "⌥⇧⌘R",
};

/** Opt-in Voice Typing shortcuts. `null` registers nothing. */
export type VoiceTypingHotkey = "ctrl_option_d" | "ctrl_option_cmd_d" | "option_shift_cmd_d";
export const VOICE_TYPING_HOTKEY_LABELS: Record<VoiceTypingHotkey, string> = {
  ctrl_option_d: "⌃⌥D",
  ctrl_option_cmd_d: "⌃⌥⌘D",
  option_shift_cmd_d: "⌥⇧⌘D",
};
export type VoiceTypingMode = "toggle" | "hold";
export type VoiceTypingState = "disabled" | "idle" | "listening" | "transcribing";
export type VoiceTypingHealthStatus = "disabled" | "ready" | "clipboard_fallback";

export interface VoiceTypingHealth {
  enabled: boolean;
  accessibility_granted: boolean;
  status: VoiceTypingHealthStatus;
  engine: LocalSttEngine;
  hotkey: VoiceTypingHotkey | null;
  mode: VoiceTypingMode;
}

export interface VoiceTypingEvent {
  state: VoiceTypingState;
  pasted: boolean | null;
  clipboard_fallback: boolean;
  message: string | null;
}

/** Settings → People. How alike two stretches of speech must sound to be one person. */
export type VoiceStrictness = "strict" | "balanced" | "relaxed";
/** The grouping threshold each preset uses, for display. Matching moves by the same 0.06. */
export const VOICE_STRICTNESS_SAME_VOICE: Record<VoiceStrictness, number> = {
  strict: 0.74,
  balanced: 0.68,
  relaxed: 0.62,
};

/** "local_only": nothing about a meeting leaves this Mac unless one request is overridden. */
export type PrivacyMode = "cloud_fast" | "local_only";
export type EmbeddingProviderKind = "none" | "openai_compatible" | "ollama";

/** Which local speech-to-text engine Local-Only mode uses. */
export type LocalSttEngine = "whisper" | "apple_speech";

export type AppleSpeechAvailability =
  | "ready"
  | "asset_required"
  | "requires_macos26"
  | "unavailable";

export interface AppleSpeechStatus {
  availability: AppleSpeechAvailability;
  message: string;
  installed_locales: number;
  locale_installed: boolean;
}

export type SecretId = "deepgram" | "anthropic" | "openai_compatible" | "embeddings";
/** Whether each key is saved. The keys themselves never reach the UI. */
export type SecretsStatus = Record<SecretId, boolean>;

export type PermissionState = "granted" | "denied" | "not_determined" | "unknown";
export type PrivacyPane = "microphone" | "system_audio" | "calendars" | "accessibility";

export interface PermissionReport {
  microphone: PermissionState;
  system_audio: PermissionState;
}

export interface LevelEvent {
  /** Linear peak, 0 to 1. */
  mic_peak: number;
  system_peak: number;
  elapsed_ms: number;
}

export interface CaptureWarning {
  track: Track;
  kind: "no_signal" | "frames_dropped" | "device_changed";
  message: string;
}

export interface RecordingState {
  meeting_id: string | null;
  elapsed_ms: number;
}

export interface SttStatusEvent {
  track: Track;
  connection: "connecting" | "live" | "reconnecting" | "closed" | "failed";
  message: string | null;
}

export interface ImportProgress {
  meeting_id: string;
  stage: "converting" | "transcribing" | "done" | "failed";
  message: string | null;
}

// ------------------------------------------------------------ local models

export type ModelId = "whisper_base" | "whisper_small" | "whisper_turbo" | "voice_embedding";
export type ModelState =
  | { state: "not_installed" }
  | { state: "downloading"; received_bytes: number }
  | { state: "installed" };

export interface ModelInfo {
  id: ModelId;
  name: string;
  description: string;
  size_bytes: number;
  /** Credit the licence requires. Show it beside the model. */
  attribution: string;
  status: ModelState;
}

export interface ModelProgress {
  id: ModelId;
  received_bytes: number;
  total_bytes: number;
  status: ModelState;
  message: string | null;
}

// ------------------------------------------------------------------ memory

export type RetrievalMode = "hybrid" | "keyword_only";

export interface MemoryStatus {
  chunks: number;
  embedded: number;
  mode: RetrievalMode;
  /** Why search is keyword-only, when it is. */
  reason: string | null;
}

export interface ChatTurn {
  question: string;
  answer: string;
}

/** Shown as `[Meeting Title @ MM:SS]`. */
export interface MemoryCitation {
  meeting_id: string;
  meeting_title: string;
  created_at: string;
  start_ms: number | null;
  has_audio: boolean;
}

export interface MemoryAnswer {
  /** Markdown. `[[n]]` marks where `citations[n]` belongs. */
  text: string;
  citations: MemoryCitation[];
  /** False when nothing relevant was found; `text` then says so. */
  grounded: boolean;
  mode: RetrievalMode;
}

export type CommitmentStatus = "open" | "done";

export interface CommitmentDraft {
  owner: string | null;
  text: string;
  due_hint: string | null;
  timestamp_ms: number | null;
}

export interface Commitment extends CommitmentDraft {
  id: string;
  meeting_id: string;
  meeting_title: string;
  status: CommitmentStatus;
  created_at: string;
}

export interface CommitmentFilter {
  meeting_id?: string;
  status?: CommitmentStatus;
}

/** Filters for the cross-meeting Commitments Hub. */
export interface CommitmentHubFilter {
  status?: CommitmentStatus;
  space?: string;
  owner?: string;
  query?: string;
  limit?: number;
  offset?: number;
}

/** One commitment in the cross-meeting hub, with its meeting metadata for context. */
export interface CommitmentHubItem {
  id: string;
  meeting_id: string;
  meeting_title: string;
  meeting_created_at: string;
  meeting_space: string;
  meeting_local_only: boolean;
  meeting_has_audio: boolean;
  owner: string | null;
  text: string;
  status: CommitmentStatus;
  due_hint: string | null;
  timestamp_ms: number | null;
  created_at: string;
}

/** One page of the Commitments Hub, with totals across every matching commitment. */
export interface CommitmentHubPage {
  items: CommitmentHubItem[];
  total: number;
  open_count: number;
  done_count: number;
  owners: string[];
}

// ---------------------------------------------------------------- speakers

/**
 * "suggested" waits for a yes or no; "auto" was named automatically and can be undone;
 * "confirmed" and "dismissed" were decided by a person.
 */
export type SpeakerMatchState = "unknown" | "suggested" | "auto" | "confirmed" | "dismissed";

export interface MeetingSpeaker {
  /** Matches `TranscriptSegment.speaker_label`. */
  label: string;
  speaker_id: string | null;
  speaker_name: string | null;
  state: SpeakerMatchState;
  score: number | null;
}

export interface Speaker {
  id: string;
  name: string;
  voiceprints: number;
  meetings: number;
}

export type SpeakerTarget =
  | { kind: "existing"; speaker_id: string }
  | { kind: "new"; name: string };

/** Speakers, commitments or the memory index of a meeting changed in the background. */
export interface MeetingInsights {
  meeting_id: string;
  warning: string | null;
}

// ---------------------------------------------------------------- calendar

export interface Attendee {
  name: string | null;
  email: string | null;
}

export interface CalendarEvent {
  id: string;
  series_id: string | null;
  title: string;
  starts_at: string;
  ends_at: string;
  calendar_name: string;
  attendees: Attendee[];
  /**
   * The call this event links to, when there is a link the app trusts. Offer "Join & Record". The
   * link itself stays in the backend, because it often holds a passcode: use `joinMeeting`.
   */
  join_service: JoinService | null;
}

export type JoinService = "zoom" | "google_meet" | "teams" | "webex";

export interface PastMeeting {
  meeting_id: string;
  title: string;
  created_at: string;
  reason: "same_series" | "shared_attendees" | "similar_title";
  /** Quoted from that meeting's notes. Not generated. */
  excerpt: string | null;
}

export interface MeetingBrief {
  event: CalendarEvent;
  past_meetings: PastMeeting[];
  open_commitments: Commitment[];
}

// ----------------------------------------------------------------- recipes

/** Built-in recipe ids start with this. They cannot be edited or deleted. */
export const BUILT_IN_RECIPE_PREFIX = "builtin:";
export const RECIPE_NAME_MAX_CHARS = 80;
export const RECIPE_INSTRUCTIONS_MAX_CHARS = 4000;

export type RecipeFormat = "markdown" | "plain_text" | "json";

export interface Recipe {
  id: string;
  name: string;
  instructions: string;
  output_format: RecipeFormat;
  built_in: boolean;
}

export interface RecipeDraft {
  name: string;
  instructions: string;
  output_format: RecipeFormat;
}

/** A saved output. Never changes the meeting's raw or enhanced notes. */
export interface RecipeRun {
  id: string;
  meeting_id: string;
  recipe_id: string;
  recipe_name: string;
  output_format: RecipeFormat;
  /** `[MM:SS]` citations point into this meeting's transcript. */
  output: string;
  llm_provider: LlmProviderKind;
  llm_model: string;
  created_at: string;
}

// ---------------------------------------------------------------- webhooks

/** `test` carries no meeting content and cannot be subscribed to. */
export type WebhookEvent = "meeting.enhanced" | "recipe.completed" | "test";
export type WebhookTrigger = "automatic" | "manual";
export type DeliveryStatus = "pending" | "delivered" | "failed" | "blocked";

export interface Webhook {
  id: string;
  name: string;
  /** HTTPS, or HTTP to 127.0.0.1, [::1] or localhost only. */
  url: string;
  enabled: boolean;
  /** Sent automatically for these. */
  event_types: WebhookEvent[];
  /** Extra headers. Their values stay in the Keychain and never reach the UI. */
  header_names: string[];
  created_at: string;
  updated_at: string;
}

export interface WebhookHeader {
  name: string;
  value: string;
}

export interface WebhookDraft {
  name: string;
  url: string;
  enabled: boolean;
  event_types: WebhookEvent[];
  /** null keeps the saved headers; a list replaces them all. */
  headers: WebhookHeader[] | null;
}

/** The only time the signing secret reaches the UI: on create and on rotate. */
export interface WebhookSecret {
  webhook: Webhook;
  signing_secret: string;
}

export interface WebhookDelivery {
  id: string;
  webhook_id: string;
  meeting_id: string | null;
  recipe_run_id: string | null;
  event: WebhookEvent;
  trigger: WebhookTrigger;
  status: DeliveryStatus;
  attempts: number;
  response_status: number | null;
  error: string | null;
  created_at: string;
  updated_at: string;
}

// ---------------------------------------------------------------- co-pilot

export const COPILOT_RECALL_INTERVAL_SECS = 45;
export const COPILOT_MAX_CARDS = 2;
export const AGENDA_ITEM_MAX_CHARS = 200;

export type AgendaSource = "calendar" | "user";
/** A meeting's agenda, or a calendar event's before its meeting starts. */
export type AgendaOwner =
  | { kind: "meeting"; meeting_id: string }
  | { kind: "event"; event_id: string };

export interface AgendaItem {
  id: string;
  owner: AgendaOwner;
  position: number;
  text: string;
  checked: boolean;
  /** Meeting time when it was checked during the recording. */
  checked_at_ms: number | null;
  source: AgendaSource;
}

/** Shown as a subtle pill the user confirms or ignores. Never checks anything itself. */
export interface AgendaSuggestion {
  meeting_id: string;
  item_id: string;
  segment_id: string;
  timestamp_ms: number;
  matched_terms: string[];
}

/** Cmd+Shift+D is a decision; Cmd+Shift+A an action, which creates an open commitment. */
export type MarkerKind = "decision" | "action";

export interface MeetingMarker {
  id: string;
  meeting_id: string;
  kind: MarkerKind;
  timestamp_ms: number;
  text: string;
  commitment_id: string | null;
  created_at: string;
}

/** Quoted from an earlier meeting by local search. Never generated. */
export interface PriorContextCard {
  /** Shown as `[Meeting Title @ MM:SS]`. */
  citation: MemoryCitation;
  excerpt: string;
  matched_terms: string[];
  shared_attendees: number;
}

export interface CopilotContext {
  meeting_id: string;
  /** At most COPILOT_MAX_CARDS, best first. Replaces the cards shown before. */
  cards: PriorContextCard[];
}

// --------------------------------------------------------------------- mcp

export interface McpConfig {
  /** This app's executable: the `command` an MCP client starts. */
  binary_path: string;
  /** Ready to paste: `{"mcpServers": {"ai-notetaker": {...}}}`. */
  config_json: string;
}

/** From really starting the server and listing its tools. */
export interface McpTestResult {
  ok: boolean;
  protocol_version: string | null;
  server_name: string | null;
  server_version: string | null;
  tools: string[];
  elapsed_ms: number;
  message: string | null;
}

// ------------------------------------------------------------------ errors

export type AppErrorKind =
  | "not_implemented"
  | "not_found"
  | "invalid_input"
  | "vault_missing"
  | "missing_api_key"
  | "microphone_denied"
  | "system_audio_denied"
  | "busy"
  | "storage"
  | "audio"
  | "transcription"
  | "llm"
  | "network"
  | "keychain"
  /** Local-Only mode stopped this. Offer to repeat the call once with allowCloud. */
  | "cloud_blocked"
  | "model_missing"
  | "calendar_denied"
  | "local_model"
  /** The meeting is Local-Only and this can never leave the Mac. Offer no override. */
  | "privacy_locked"
  /** The meeting file changed in another app. Nothing was written: offer Reload or Keep mine. */
  | "conflict";

/** What a rejected `api` call throws. */
export interface AppError {
  kind: AppErrorKind;
  message: string;
}

// ------------------------------------------------------------ Phase 3.5

/** Another app is using the microphone: probably a meeting. Never takes focus. */
export interface MeetingDetection {
  /** One per stretch of microphone use. */
  id: string;
  /** RFC 3339 UTC. */
  started_at: string;
  /** The app using the microphone, when macOS names it. */
  app_name: string | null;
  /** A calendar event in progress or about to start: record against it. */
  event: CalendarEvent | null;
}

export type DetectionClearReason = "mic_idle" | "recording" | "dismissed" | "snoozed" | "disabled";

export interface DetectionCleared {
  id: string;
  reason: DetectionClearReason;
}

/** The menu bar item or the global shortcut started or stopped a recording, or could not. */
export interface OutsideRecording {
  /** The meeting started or stopped. `null` when nothing happened. */
  meeting: Meeting | null;
  /** Whether a recording is running now. */
  recording: boolean;
  /** Why nothing happened, as the commands would have rejected. */
  error: AppError | null;
}

export type VaultChange = "modified" | "moved" | "missing";

/** A meeting file was changed by another app and the index has taken it in. */
export interface VaultMeetingUpdated {
  meeting_id: string;
  change: VaultChange;
  title_changed: boolean;
  raw_changed: boolean;
  enhanced_changed: boolean;
  /** The meeting as stored after the change. */
  meeting: Meeting;
}

/** Which text to copy or export. Read from what is saved, never from the screen. */
export type NoteSource =
  | { kind: "enhanced" }
  | { kind: "raw" }
  | { kind: "recipe_run"; run_id: string };

/** `rich`: HTML and plain text without citations. `markdown`: as saved, with citations. */
export type CopyFormat = "rich" | "markdown";

// -------------------------------------------------------------- Phase 4

/** A folder of the vault that holds meetings. */
export interface Space {
  /** Relative to the vault, such as "Clients/Acme". Never empty. */
  path: string;
  /** The last part of `path`. */
  name: string;
  /** Meetings directly in this folder. */
  meetings: number;
  /** Preselect this one in Recipes for the Space's meetings. */
  default_recipe_id: string | null;
}

export const GLOSSARY_MAX_TERMS = 200;
export const GLOSSARY_TERM_MAX_CHARS = 60;
export const GLOSSARY_HINT_MAX_CHARS = 120;

export interface GlossaryDraft {
  term: string;
  /** What it means or how it sounds. For language models only. */
  hint: string | null;
}

export interface GlossaryTerm extends GlossaryDraft {
  id: string;
  created_at: string;
}

export interface RetranscribeOptions {
  engine:
    | { kind: "cloud"; model: string }
    | { kind: "local"; model: Exclude<ModelId, "voice_embedding"> }
    | { kind: "apple_speech" };
  /** `null` detects the language. */
  language: SttLanguage | null;
}

export interface HealthPermissions {
  microphone: PermissionState;
  system_audio: PermissionState;
  calendars: PermissionState;
}

export interface AudioDeviceHealth {
  default_input: string | null;
  default_output: string | null;
}

export interface VaultHealth {
  configured: boolean;
  accessible: boolean;
  watcher_state: "unset" | "watching" | "missing";
  redacted_path: string | null;
}

export interface InboxHealth {
  enabled: boolean;
  state: InboxStatus["state"];
  waiting: number;
  existing: number;
  redacted_path: string | null;
}

export interface McpHealth {
  install_location_ok: boolean;
  translocated: boolean;
  warning: string | null;
  redacted_binary_path: string | null;
  allow_local_only: boolean;
}

export interface HealthReport {
  app_version: string;
  macos_version: string;
  db_schema_version: number;
  sqlite_integrity_ok: boolean;
  sqlite_integrity_summary: string;
  permissions: HealthPermissions;
  audio_devices: AudioDeviceHealth;
  vault: VaultHealth;
  inbox: InboxHealth;
  mcp: McpHealth;
  privacy_mode: PrivacyMode;
  local_stt_engine: LocalSttEngine;
  apple_speech: AppleSpeechStatus;
  installed_models: ModelId[];
  secrets_configured: SecretsStatus;
  generated_at: string;
  /** Optional for older fixtures; never prompts for Accessibility. */
  voice_typing?: VoiceTypingHealth;
}

export interface InboxStatus {
  /** "waiting": files wait for a recording to end, a key or a model; `message` says which. */
  state: "off" | "watching" | "importing" | "waiting" | "folder_missing";
  /** Files that are ready and not imported yet. */
  waiting: number;
  /** Files that were there when the inbox was turned on. Left alone until the user asks. */
  existing: number;
  message: string | null;
  /** Newest first, at most 10. */
  recent: InboxImport[];
}

export interface InboxImport {
  file_name: string;
  /** Null once its meeting was deleted, or when the file could not be read as audio. */
  meeting_id: string | null;
  state: "importing" | "imported" | "failed";
  error: string | null;
  created_at: string;
}

export interface VaultStatus {
  /** "missing": the folder is gone, for example on a disk not connected. It is looked for again. */
  state: "unset" | "watching" | "missing";
}

/** Save what is unsaved, then call `quitFlushed` with the token, even when saving failed. */
export interface QuitFlush {
  token: number;
}

export function isAppError(value: unknown): value is AppError {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as AppError).kind === "string" &&
    typeof (value as AppError).message === "string"
  );
}

export const api = {
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<Settings>("save_settings", { settings }),
  /** The quick switch beside a recording. Works at once. Resolves with the saved settings. */
  setEchoSuppression: (enabled: boolean) =>
    invoke<Settings>("set_echo_suppression", { enabled }),
  secretsStatus: () => invoke<SecretsStatus>("secrets_status"),
  /** Pass null to remove the key. */
  setSecret: (id: SecretId, value: string | null) =>
    invoke<SecretsStatus>("set_secret", { id, value }),

  listMeetings: () => invoke<Meeting[]>("list_meetings"),
  getMeeting: (id: string) => invoke<MeetingDetail>("get_meeting", { id }),
  renameMeeting: (id: string, title: string) => invoke<Meeting>("rename_meeting", { id, title }),
  deleteMeeting: (id: string) => invoke<void>("delete_meeting", { id }),
  /**
   * Replaces the raw notes and all of their anchors together. `baseRawNotes`: the raw notes last
   * read or saved. If another app changed the file since, rejects with "conflict" and writes
   * nothing. `null` writes over whatever is there ("Keep mine").
   */
  saveRawNotes: (
    id: string,
    rawNotes: string,
    anchors: AnchorDraft[],
    baseRawNotes: string | null = null,
  ) => invoke<void>("save_raw_notes", { id, rawNotes, anchors, baseRawNotes }),
  /**
   * Puts notes that cannot be saved in a new file beside the meeting's ("… (unsaved notes).md") and
   * resolves with its name. For quitting only: elsewhere, ask the person what to do.
   */
  saveNotesCopy: (id: string, rawNotes: string) =>
    invoke<string>("save_notes_copy", { id, rawNotes }),
  searchMeetings: (query: string, limit = 50) =>
    invoke<SearchHit[]>("search_meetings", { query, limit }),
  /** Rejects with "busy" while the meeting is being transcribed again. */
  purgeAudio: (id: string) => invoke<Meeting>("purge_audio", { id }),

  listSpaces: () => invoke<Space[]>("list_spaces"),
  /** `path` relative to the vault. Creates the folder, and any above it. */
  createSpace: (path: string) => invoke<Space>("create_space", { path }),
  /** `name` replaces the last part of `path`. The meetings in it move along. */
  renameSpace: (path: string, name: string) => invoke<Space>("rename_space", { path, name }),
  /** Only an empty folder. Rejects with "busy" when anything is in it. */
  deleteSpace: (path: string) => invoke<void>("delete_space", { path }),
  setSpaceDefaultRecipe: (path: string, recipeId: string | null) =>
    invoke<Space>("set_space_default_recipe", { path, recipeId }),
  /** `space`: "" for the vault folder itself. */
  moveMeeting: (id: string, space: string) => invoke<Meeting>("move_meeting", { id, space }),

  listGlossary: () => invoke<GlossaryTerm[]>("list_glossary"),
  addGlossaryTerm: (draft: GlossaryDraft) => invoke<GlossaryTerm>("add_glossary_term", { draft }),
  updateGlossaryTerm: (id: string, draft: GlossaryDraft) =>
    invoke<GlossaryTerm>("update_glossary_term", { id, draft }),
  deleteGlossaryTerm: (id: string) => invoke<void>("delete_glossary_term", { id }),

  getPermissions: () => invoke<PermissionReport>("get_permissions"),
  requestPermissions: () => invoke<PermissionReport>("request_permissions"),
  openPrivacySettings: (pane: PrivacyPane) => invoke<void>("open_privacy_settings", { pane }),
  recordingState: () => invoke<RecordingState>("recording_state"),
  /** With an event, the title and attendees come from the calendar. */
  startRecording: (
    title: string | null = null,
    eventId: string | null = null,
    space: string | null = null,
  ) => invoke<Meeting>("start_recording", { title, eventId, space }),
  stopRecording: () => invoke<Meeting>("stop_recording"),
  /** Starts a quick microphone-only voice memo. `space`: null uses `voice_memo_space`. */
  startVoiceMemo: (space: string | null = null) =>
    invoke<Meeting>("start_voice_memo", { space }),

  /** Resolves once the meeting exists; `import-progress` events report the rest. */
  importAudio: (path: string, space: string | null = null) =>
    invoke<Meeting>("import_audio", { path, space }),
  /**
   * Transcribes the stored audio again and puts the new transcript in place of the old one. Notes
   * stay. Resolves when done; `import-progress` events report the rest. Rejects with
   * "privacy_locked" for a Local-Only meeting and a cloud engine: offer no override.
   */
  retranscribeMeeting: (id: string, options: RetranscribeOptions) =>
    invoke<MeetingDetail>("retranscribe_meeting", { id, options }),
  inboxStatus: () => invoke<InboxStatus>("inbox_status"),
  importExistingInboxFiles: () => invoke<InboxStatus>("import_existing_inbox_files"),
  /** Rejects with "cloud_blocked" in Local-Only mode unless the model is local. */
  enhanceNotes: (id: string, allowCloud = false) =>
    invoke<MeetingDetail>("enhance_notes", { id, allowCloud }),

  appleSpeechStatus: (language: SttLanguage | null = null) =>
    invoke<AppleSpeechStatus>("apple_speech_status", { language }),
  installAppleSpeechAsset: (language: SttLanguage | null = null) =>
    invoke<AppleSpeechStatus>("install_apple_speech_asset", { language }),

  getHealthReport: () => invoke<HealthReport>("get_health_report"),
  exportRedactedDiagnostics: () => invoke<string | null>("export_redacted_diagnostics"),

  voiceTypingStatus: () => invoke<VoiceTypingHealth>("voice_typing_status"),
  requestAccessibilityPermission: () => invoke<boolean>("request_accessibility_permission"),
  startVoiceTyping: () => invoke<void>("start_voice_typing"),
  stopVoiceTyping: () => invoke<void>("stop_voice_typing"),

  listModels: () => invoke<ModelInfo[]>("list_models"),
  /** Resolves when installed; `model-progress` events report the rest. */
  downloadModel: (id: ModelId) => invoke<ModelInfo[]>("download_model", { id }),
  cancelModelDownload: (id: ModelId) => invoke<void>("cancel_model_download", { id }),
  deleteModel: (id: ModelId) => invoke<ModelInfo[]>("delete_model", { id }),

  /**
   * `space`: null asks every meeting, "" those in the vault folder itself, and a path that Space
   * and the ones below it. Rejects with "cloud_blocked" like `enhanceNotes`.
   */
  askMemory: (
    question: string,
    history: ChatTurn[],
    allowCloud = false,
    space: string | null = null,
  ) => invoke<MemoryAnswer>("ask_memory", { question, history, allowCloud, space }),
  memoryStatus: () => invoke<MemoryStatus>("memory_status"),
  /** Embeds anything waiting, for example after choosing an embedding model. */
  updateMemory: () => invoke<MemoryStatus>("update_memory"),
  listCommitments: (filter: CommitmentFilter = {}) =>
    invoke<Commitment[]>("list_commitments", { filter }),
  listCommitmentsHub: (filter: CommitmentHubFilter = {}) =>
    invoke<CommitmentHubPage>("list_commitments_hub", { filter }),
  createCommitment: (meetingId: string, draft: CommitmentDraft) =>
    invoke<Commitment>("create_commitment", { meetingId, draft }),
  updateCommitment: (id: string, draft: CommitmentDraft) =>
    invoke<Commitment>("update_commitment", { id, draft }),
  setCommitmentStatus: (id: string, status: CommitmentStatus) =>
    invoke<Commitment>("set_commitment_status", { id, status }),
  deleteCommitment: (id: string) => invoke<void>("delete_commitment", { id }),

  listSpeakers: () => invoke<Speaker[]>("list_speakers"),
  /** The next three resolve to the meeting's speakers after the change. */
  assignSpeaker: (meetingId: string, label: string, target: SpeakerTarget) =>
    invoke<MeetingSpeaker[]>("assign_speaker", { meetingId, label, target }),
  /** Undoes a name, automatic or not. */
  clearSpeaker: (meetingId: string, label: string) =>
    invoke<MeetingSpeaker[]>("clear_speaker", { meetingId, label }),
  dismissSpeaker: (meetingId: string, label: string) =>
    invoke<MeetingSpeaker[]>("dismiss_speaker", { meetingId, label }),
  renameSpeaker: (id: string, name: string) => invoke<Speaker[]>("rename_speaker", { id, name }),
  mergeSpeakers: (from: string, into: string) =>
    invoke<Speaker[]>("merge_speakers", { from, into }),
  deleteSpeaker: (id: string) => invoke<Speaker[]>("delete_speaker", { id }),
  deleteVoiceprints: (id: string) => invoke<Speaker[]>("delete_voiceprints", { id }),

  getCalendarPermission: () => invoke<PermissionState>("get_calendar_permission"),
  requestCalendarPermission: () => invoke<PermissionState>("request_calendar_permission"),
  /** The next 24 hours. Rejects with "calendar_denied" without access. */
  upcomingEvents: () => invoke<CalendarEvent[]>("upcoming_events"),
  eventBrief: (eventId: string) => invoke<MeetingBrief>("event_brief", { eventId }),
  /** Opens the event's call. Start the recording first: the call's window takes the focus. */
  joinMeeting: (eventId: string) => invoke<void>("join_meeting", { eventId }),

  mcpConfig: () => invoke<McpConfig>("mcp_config"),
  /** Starts the real server and lists its tools. Failure is in the result, not thrown. */
  testMcpServer: () => invoke<McpTestResult>("test_mcp_server"),

  listRecipes: () => invoke<Recipe[]>("list_recipes"),
  createRecipe: (draft: RecipeDraft) => invoke<Recipe>("create_recipe", { draft }),
  updateRecipe: (id: string, draft: RecipeDraft) =>
    invoke<Recipe>("update_recipe", { id, draft }),
  deleteRecipe: (id: string) => invoke<void>("delete_recipe", { id }),
  /** Rejects with "cloud_blocked" like `enhanceNotes`. */
  runRecipe: (meetingId: string, recipeId: string, allowCloud = false) =>
    invoke<RecipeRun>("run_recipe", { meetingId, recipeId, allowCloud }),
  listRecipeRuns: (meetingId: string) => invoke<RecipeRun[]>("list_recipe_runs", { meetingId }),
  deleteRecipeRun: (id: string) => invoke<void>("delete_recipe_run", { id }),

  listWebhooks: () => invoke<Webhook[]>("list_webhooks"),
  createWebhook: (draft: WebhookDraft) => invoke<WebhookSecret>("create_webhook", { draft }),
  updateWebhook: (id: string, draft: WebhookDraft) =>
    invoke<Webhook>("update_webhook", { id, draft }),
  deleteWebhook: (id: string) => invoke<void>("delete_webhook", { id }),
  rotateWebhookSecret: (id: string) => invoke<WebhookSecret>("rotate_webhook_secret", { id }),
  /**
   * Rejects with "privacy_locked" for a Local-Only meeting (offer nothing), or with
   * "cloud_blocked" in Local-Only mode (offer to send once with allowCloud).
   * Resolves as the delivery starts; `webhook-delivery` events report the rest.
   */
  sendWebhook: (
    webhookId: string,
    meetingId: string,
    recipeRunId: string | null = null,
    allowCloud = false,
  ) =>
    invoke<WebhookDelivery>("send_webhook", { webhookId, meetingId, recipeRunId, allowCloud }),
  sendTestWebhook: (webhookId: string) =>
    invoke<WebhookDelivery>("send_test_webhook", { webhookId }),
  retryWebhookDelivery: (deliveryId: string, allowCloud = false) =>
    invoke<WebhookDelivery>("retry_webhook_delivery", { deliveryId, allowCloud }),
  listWebhookDeliveries: (webhookId: string | null = null, limit = 50) =>
    invoke<WebhookDelivery[]>("list_webhook_deliveries", { webhookId, limit }),

  agendaItems: (owner: AgendaOwner) => invoke<AgendaItem[]>("agenda_items", { owner }),
  addAgendaItem: (owner: AgendaOwner, text: string) =>
    invoke<AgendaItem[]>("add_agenda_item", { owner, text }),
  updateAgendaItem: (id: string, text: string) =>
    invoke<AgendaItem[]>("update_agenda_item", { id, text }),
  setAgendaItemChecked: (id: string, checked: boolean, checkedAtMs: number | null = null) =>
    invoke<AgendaItem[]>("set_agenda_item_checked", { id, checked, checkedAtMs }),
  deleteAgendaItem: (id: string) => invoke<AgendaItem[]>("delete_agenda_item", { id }),
  createMarker: (meetingId: string, kind: MarkerKind, timestampMs: number, text: string) =>
    invoke<MeetingMarker>("create_marker", { meetingId, kind, timestampMs, text }),
  updateMarker: (id: string, text: string) => invoke<MeetingMarker>("update_marker", { id, text }),
  /** Also deletes the commitment an action marker created. */
  deleteMarker: (id: string) => invoke<void>("delete_marker", { id }),
  listMarkers: (meetingId: string) => invoke<MeetingMarker[]>("list_markers", { meetingId }),
  copilotContext: (meetingId: string) => invoke<CopilotContext>("copilot_context", { meetingId }),

  /** The open prompt, for a window opened after it appeared. */
  meetingDetection: () => invoke<MeetingDetection | null>("meeting_detection"),
  /** Until the microphone goes idle, and for its calendar event. */
  dismissMeetingDetection: (id: string) => invoke<void>("dismiss_meeting_detection", { id }),
  /** No prompt for 30 minutes. */
  snoozeMeetingDetection: (id: string) => invoke<void>("snooze_meeting_detection", { id }),
  /** Save unsaved raw notes first: the saved text is what is copied. Rejects if macOS refuses. */
  copyNote: (meetingId: string, source: NoteSource, format: CopyFormat) =>
    invoke<void>("copy_note", { meetingId, source, format }),
  /** Opens the Save panel. Resolves with the file name, or null when cancelled. */
  exportNote: (meetingId: string, source: NoteSource) =>
    invoke<string | null>("export_note", { meetingId, source }),

  vaultStatus: () => invoke<VaultStatus>("vault_status"),
  quitFlushed: (token: number) => invoke<void>("quit_flushed", { token }),
};

interface EventPayloads {
  "audio-level": LevelEvent;
  "capture-warning": CaptureWarning;
  "recording-state": RecordingState;
  "transcript-segment": TranscriptSegment;
  "stt-status": SttStatusEvent;
  "import-progress": ImportProgress;
  "model-progress": ModelProgress;
  "meeting-insights": MeetingInsights;
  /** `upcomingEvents` has something new. */
  "calendar-changed": null;
  /** A meeting is about to start. */
  "brief-ready": MeetingBrief;
  "copilot-context": CopilotContext;
  "agenda-suggestion": AgendaSuggestion;
  /** Each time a delivery changes. */
  "webhook-delivery": WebhookDelivery;
  "meeting-detected": MeetingDetection;
  "meeting-detection-cleared": DetectionCleared;
  "vault-meeting-updated": VaultMeetingUpdated;
  "recording-changed-outside": OutsideRecording;
  "vault-status": VaultStatus;
  "flush-before-quit": QuitFlush;
  "inbox-status": InboxStatus;
  /** The Audio Inbox made a meeting. Add it to the list; never open it. */
  "meeting-added": Meeting;
  /** The vault's folders, or what is in them, changed outside the window. */
  "spaces-changed": null;
  "voice-typing-status": VoiceTypingEvent;
}

export function on<Name extends keyof EventPayloads>(
  name: Name,
  handler: (payload: EventPayloads[Name]) => void,
): Promise<UnlistenFn> {
  return listen<EventPayloads[Name]>(name, (event) => handler(event.payload));
}

/** URL an `<audio>` element can play and seek. */
export function audioUrl(audioPath: string): string {
  return convertFileSrc(audioPath);
}
