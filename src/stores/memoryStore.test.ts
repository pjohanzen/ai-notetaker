import { beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => path,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));

import type { ChatTurn, Commitment, Meeting, Settings } from "../types/ipc";
import { useAppStore } from "./appStore";
import { useMemoryStore } from "./memoryStore";
import { useRecordingStore } from "./recordingStore";
import { useTranscriptStore } from "./transcriptStore";

const SETTINGS: Settings = {
  vault_path: "/vault",
  stt_model: "nova-3",
  llm_provider: "anthropic",
  llm_base_url: null,
  llm_model: "some-model",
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
  disclosure_notice:
    "I'm using a local AI note taker for this call. Let me know if you'd prefer I turn it off.",
  inbox_enabled: false,
  inbox_path: null,
  inbox_space: "",
  inbox_local_only: false,
  inbox_after_import: "leave",
};

const meeting = (id: string): Meeting => ({
  id,
  title: `Meeting ${id}`,
  created_at: "2026-01-05T09:00:00Z",
  duration_sec: 60,
  audio_path: null,
  audio_expires_at: null,
  status: "ready",
  vault_path: `/vault/${id}.md`,
  local_only: false,
  space: "",
  audio_layout: "me_others",
});

const commitment = (id: string, meetingId: string): Commitment => ({
  id,
  meeting_id: meetingId,
  meeting_title: `Meeting ${meetingId}`,
  owner: null,
  text: `Do ${id}`,
  status: "open",
  due_hint: null,
  timestamp_ms: null,
  created_at: "2026-01-05T09:00:00Z",
});

const detail = (id: string) => ({
  meeting: meeting(id),
  raw_notes: "",
  enhanced_notes: null,
  segments: [],
  anchors: [],
  speakers: [],
  attendees: [],
  enhanced_origins: [],
});

const answer = (text: string) => ({ text, citations: [], grounded: true, mode: "hybrid" });

beforeEach(() => {
  invokeMock.mockReset();
  useAppStore.getState().resetForTests();
  useAppStore.setState({ settings: SETTINGS });
});

describe("commitments", () => {
  it("never shows one meeting's commitments under another", async () => {
    let failing = false;
    invokeMock.mockImplementation(async (cmd: string, args?: { id?: string }) => {
      if (cmd === "get_meeting") return detail(args!.id!);
      if (cmd === "start_recording") return { ...meeting("live"), status: "recording" };
      if (cmd === "list_commitments") {
        if (failing) throw { kind: "storage", message: "Disk error" };
        return [commitment("c1", "m1")];
      }
      return undefined;
    });
    await useAppStore.getState().selectMeeting("m1");
    await vi.waitFor(() =>
      expect(useMemoryStore.getState().meetingCommitments.map((c) => c.id)).toEqual(["c1"]),
    );

    failing = true;
    await useAppStore.getState().startRecording(null);
    expect(useMemoryStore.getState().meetingCommitmentsId).toBe("live");
    expect(useMemoryStore.getState().meetingCommitments).toEqual([]);
  });
});

describe("asking", () => {
  it("closes the question about sending as soon as it is answered", async () => {
    let finish = (_: unknown) => {};
    invokeMock.mockImplementation(async (cmd: string, args?: { allowCloud?: boolean }) => {
      if (cmd !== "ask_memory") return undefined;
      if (!args!.allowCloud) throw { kind: "cloud_blocked", message: "Blocked" };
      return new Promise((resolve) => {
        finish = resolve;
      });
    });
    await useMemoryStore.getState().ask("What was agreed?");

    // The app is in Cloud Fast, so the reason has to be the meeting.
    const dialog = useAppStore.getState().confirmDialog!;
    expect(dialog.body).toContain("a meeting recorded in Local-Only mode");
    expect(dialog.body).toContain("your question and the matching meeting passages");

    await dialog.onConfirm();
    expect(useMemoryStore.getState().isAsking).toBe(true);
    finish(answer("Friday."));
    await vi.waitFor(() => expect(useMemoryStore.getState().isAsking).toBe(false));
    expect(useMemoryStore.getState().messages.map((m) => m.answer?.text)).toEqual(["Friday."]);
  });

  it("does not carry private answers along to a cloud model", async () => {
    const histories: ChatTurn[][] = [];
    invokeMock.mockImplementation(async (cmd: string, args?: { history: ChatTurn[] }) => {
      if (cmd !== "ask_memory") return undefined;
      histories.push(args!.history);
      return answer(`Answer ${histories.length}`);
    });
    const ask = useMemoryStore.getState().ask;
    const setMode = (privacy_mode: Settings["privacy_mode"]) =>
      useAppStore.setState({ settings: { ...SETTINGS, privacy_mode } });

    setMode("local_only");
    await ask("Private?");
    setMode("cloud_fast");
    await ask("Public?");
    await ask("Allowed once?", true);
    await ask("Afterwards?");
    setMode("local_only");
    await ask("Local again?");

    expect(histories.map((h) => h.map((turn) => turn.question))).toEqual([
      [],
      [],
      ["Public?"],
      ["Public?"],
      ["Private?", "Public?", "Allowed once?", "Afterwards?"],
    ]);
  });

  it("says when a model behind a local address runs in the cloud", async () => {
    invokeMock.mockRejectedValue({ kind: "cloud_blocked", message: "Blocked" });
    useAppStore.setState({
      settings: {
        ...SETTINGS,
        privacy_mode: "local_only",
        llm_provider: "ollama",
        llm_model: "big:cloud",
      },
    });
    await useMemoryStore.getState().ask("What was agreed?");
    expect(useAppStore.getState().confirmDialog!.body).toContain(
      "which passes it on to a cloud service",
    );
  });
});

describe("meeting-insights", () => {
  it("does not replace the live transcript of the meeting being recorded", async () => {
    invokeMock.mockImplementation(async (cmd: string) =>
      cmd === "get_meeting" ? detail("live") : [],
    );
    const line = {
      id: "s1",
      meeting_id: "live",
      track: "me" as const,
      speaker_label: "Me",
      start_ms: 0,
      end_ms: 900,
      text: "Just said",
      is_final: true,
    };
    useAppStore.setState({ activeMeetingId: "live", activeMeeting: meeting("live") });
    useTranscriptStore.getState().setMeetingTranscript("live", [line]);
    useRecordingStore.getState().applyRecordingState({ meeting_id: "live", elapsed_ms: 1_000 });

    await useAppStore.getState().handleMeetingInsights({ meeting_id: "live", warning: null });
    expect(useTranscriptStore.getState().segments).toEqual([line]);
  });
});
