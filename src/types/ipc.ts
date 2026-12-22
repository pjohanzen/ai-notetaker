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
}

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
}

/** "local_only": nothing about a meeting leaves this Mac unless one request is overridden. */
export type PrivacyMode = "cloud_fast" | "local_only";
export type EmbeddingProviderKind = "none" | "openai_compatible" | "ollama";

export type SecretId = "deepgram" | "anthropic" | "openai_compatible" | "embeddings";
/** Whether each key is saved. The keys themselves never reach the UI. */
export type SecretsStatus = Record<SecretId, boolean>;

export type PermissionState = "granted" | "denied" | "not_determined" | "unknown";
export type PrivacyPane = "microphone" | "system_audio" | "calendars";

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
}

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
  | "local_model";

/** What a rejected `api` call throws. */
export interface AppError {
  kind: AppErrorKind;
  message: string;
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
  secretsStatus: () => invoke<SecretsStatus>("secrets_status"),
  /** Pass null to remove the key. */
  setSecret: (id: SecretId, value: string | null) =>
    invoke<SecretsStatus>("set_secret", { id, value }),

  listMeetings: () => invoke<Meeting[]>("list_meetings"),
  getMeeting: (id: string) => invoke<MeetingDetail>("get_meeting", { id }),
  renameMeeting: (id: string, title: string) => invoke<Meeting>("rename_meeting", { id, title }),
  deleteMeeting: (id: string) => invoke<void>("delete_meeting", { id }),
  /** Replaces the raw notes and all of their anchors together. */
  saveRawNotes: (id: string, rawNotes: string, anchors: AnchorDraft[]) =>
    invoke<void>("save_raw_notes", { id, rawNotes, anchors }),
  searchMeetings: (query: string, limit = 50) =>
    invoke<SearchHit[]>("search_meetings", { query, limit }),
  purgeAudio: (id: string) => invoke<Meeting>("purge_audio", { id }),

  getPermissions: () => invoke<PermissionReport>("get_permissions"),
  requestPermissions: () => invoke<PermissionReport>("request_permissions"),
  openPrivacySettings: (pane: PrivacyPane) => invoke<void>("open_privacy_settings", { pane }),
  recordingState: () => invoke<RecordingState>("recording_state"),
  /** With an event, the title and attendees come from the calendar. */
  startRecording: (title: string | null = null, eventId: string | null = null) =>
    invoke<Meeting>("start_recording", { title, eventId }),
  stopRecording: () => invoke<Meeting>("stop_recording"),

  /** Resolves once the meeting exists; `import-progress` events report the rest. */
  importAudio: (path: string) => invoke<Meeting>("import_audio", { path }),
  /** Rejects with "cloud_blocked" in Local-Only mode unless the model is local. */
  enhanceNotes: (id: string, allowCloud = false) =>
    invoke<MeetingDetail>("enhance_notes", { id, allowCloud }),

  listModels: () => invoke<ModelInfo[]>("list_models"),
  /** Resolves when installed; `model-progress` events report the rest. */
  downloadModel: (id: ModelId) => invoke<ModelInfo[]>("download_model", { id }),
  cancelModelDownload: (id: ModelId) => invoke<void>("cancel_model_download", { id }),
  deleteModel: (id: ModelId) => invoke<ModelInfo[]>("delete_model", { id }),

  /** Rejects with "cloud_blocked" like `enhanceNotes`. */
  askMemory: (question: string, history: ChatTurn[], allowCloud = false) =>
    invoke<MemoryAnswer>("ask_memory", { question, history, allowCloud }),
  memoryStatus: () => invoke<MemoryStatus>("memory_status"),
  /** Embeds anything waiting, for example after choosing an embedding model. */
  updateMemory: () => invoke<MemoryStatus>("update_memory"),
  listCommitments: (filter: CommitmentFilter = {}) =>
    invoke<Commitment[]>("list_commitments", { filter }),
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
