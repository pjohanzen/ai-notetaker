/** Fixtures for tests only. Nothing in the app imports this file. */
import type { HealthReport, Meeting, MeetingDetail, Settings, Space } from "../types/ipc";

export const BASE_SETTINGS: Settings = {
  vault_path: "/vault",
  stt_model: "nova-3",
  llm_provider: "anthropic",
  llm_base_url: null,
  llm_model: "claude-sonnet-4-5",
  audio_retention: "days_14",
  privacy_mode: "cloud_fast",
  whisper_model: "whisper_base",
  embedding_provider: "none",
  embedding_base_url: null,
  embedding_model: "",
  mcp_allow_local_only: false,
  voice_strictness: "balanced",
  copilot_enabled: false,
  tray_enabled: true,
  keep_running_in_tray: false,
  meeting_detection_enabled: true,
  global_hotkey: null,
  stt_language: null,
  echo_suppression: false,
  disclosure_notice: "I'm using a local AI note taker for this call.",
  inbox_enabled: false,
  inbox_path: null,
  inbox_space: "",
  inbox_local_only: false,
  inbox_after_import: "leave",
  local_stt_engine: "whisper",
};

export function makeMeeting(id: string, overrides: Partial<Meeting> = {}): Meeting {
  return {
    id,
    title: `Meeting ${id}`,
    created_at: "2026-01-05T09:00:00Z",
    duration_sec: 120,
    audio_path: `/audio/${id}.m4a`,
    audio_expires_at: "2099-01-19T09:00:00Z",
    status: "ready",
    vault_path: `/vault/${id}.md`,
    local_only: false,
    space: "",
    audio_layout: "me_others",
    ...overrides,
  };
}

export function makeDetail(
  meeting: Meeting,
  overrides: Partial<MeetingDetail> = {},
): MeetingDetail {
  return {
    meeting,
    raw_notes: "",
    enhanced_notes: null,
    segments: [],
    anchors: [],
    speakers: [],
    attendees: [],
    enhanced_origins: [],
    ...overrides,
  };
}

export function makeHealthReport(overrides: Partial<HealthReport> = {}): HealthReport {
  return {
    app_version: "0.1.0",
    macos_version: "26.0",
    db_schema_version: 6,
    sqlite_integrity_ok: true,
    sqlite_integrity_summary: "ok",
    permissions: { microphone: "granted", system_audio: "granted", calendars: "granted" },
    audio_devices: { default_input: "MacBook Microphone", default_output: "MacBook Speakers" },
    vault: {
      configured: true,
      accessible: true,
      watcher_state: "watching",
      redacted_path: "~/Notes",
    },
    inbox: { enabled: false, state: "off", waiting: 0, existing: 0, redacted_path: null },
    mcp: {
      install_location_ok: true,
      translocated: false,
      warning: null,
      redacted_binary_path: "/Applications/AI Notetaker.app/Contents/MacOS/ai-notetaker",
      allow_local_only: false,
    },
    privacy_mode: "cloud_fast",
    local_stt_engine: "whisper",
    apple_speech: {
      availability: "ready",
      message: "Ready",
      installed_locales: 2,
      locale_installed: true,
    },
    installed_models: ["whisper_base"],
    secrets_configured: {
      deepgram: true,
      anthropic: true,
      openai_compatible: false,
      embeddings: false,
    },
    generated_at: "2026-12-25T12:00:00Z",
    ...overrides,
  };
}

export function makeSpace(path: string, meetings = 0, recipe: string | null = null): Space {
  const parts = path.split("/");
  return { path, name: parts[parts.length - 1]!, meetings, default_recipe_id: recipe };
}

/** Answers by command name. What a test does not say gets a quiet, empty answer. */
export type Handlers = Record<string, (args: any) => unknown>;

export function backend(handlers: Handlers = {}) {
  const defaults: Handlers = {
    get_settings: () => BASE_SETTINGS,
    secrets_status: () => ({
      deepgram: true,
      anthropic: true,
      openai_compatible: false,
      embeddings: false,
    }),
    get_permissions: () => ({ microphone: "granted", system_audio: "granted" }),
    recording_state: () => ({ meeting_id: null, elapsed_ms: 0 }),
    list_meetings: () => [],
    list_spaces: () => [],
    list_models: () => [],
    list_commitments: () => [],
    list_speakers: () => [],
    list_recipes: () => [],
    list_recipe_runs: () => [],
    list_webhooks: () => [],
    list_glossary: () => [],
    memory_status: () => ({ chunks: 0, embedded: 0, mode: "hybrid", reason: null }),
    get_calendar_permission: () => "not_determined",
    meeting_detection: () => null,
    vault_status: () => ({ state: "watching" }),
    apple_speech_status: () => ({
      availability: "ready",
      message: "Ready",
      installed_locales: 2,
      locale_installed: true,
    }),
    install_apple_speech_asset: () => ({
      availability: "ready",
      message: "Ready",
      installed_locales: 3,
      locale_installed: true,
    }),
    get_health_report: () => makeHealthReport(),
    inbox_status: () => ({
      state: "off",
      waiting: 0,
      existing: 0,
      message: null,
      recent: [],
    }),
  };
  return async (command: string, args?: unknown): Promise<unknown> => {
    const handler = handlers[command] ?? defaults[command];
    return handler ? handler(args) : undefined;
  };
}
