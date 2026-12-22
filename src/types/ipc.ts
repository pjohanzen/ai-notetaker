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
}

export type SecretId = "deepgram" | "anthropic" | "openai_compatible";
/** Whether each key is saved. The keys themselves never reach the UI. */
export type SecretsStatus = Record<SecretId, boolean>;

export type PermissionState = "granted" | "denied" | "not_determined" | "unknown";
export type PrivacyPane = "microphone" | "system_audio";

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
  | "keychain";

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
  startRecording: (title: string | null = null) => invoke<Meeting>("start_recording", { title }),
  stopRecording: () => invoke<Meeting>("stop_recording"),

  /** Resolves once the meeting exists; `import-progress` events report the rest. */
  importAudio: (path: string) => invoke<Meeting>("import_audio", { path }),
  enhanceNotes: (id: string) => invoke<MeetingDetail>("enhance_notes", { id }),
};

interface EventPayloads {
  "audio-level": LevelEvent;
  "capture-warning": CaptureWarning;
  "recording-state": RecordingState;
  "transcript-segment": TranscriptSegment;
  "stt-status": SttStatusEvent;
  "import-progress": ImportProgress;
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
