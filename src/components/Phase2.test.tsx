import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  Commitment,
  Meeting,
  MeetingBrief,
  MeetingDetail,
  MeetingSpeaker,
  ModelInfo,
  Settings,
  Speaker,
} from "../types/ipc";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(() => Promise.resolve(null)),
}));

import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore } from "../stores/appStore";
import { useMemoryStore } from "../stores/memoryStore";
import { useModelStore } from "../stores/modelStore";
import { usePlayerStore } from "../stores/playerStore";
import { useRecordingStore } from "../stores/recordingStore";
import { useTranscriptStore } from "../stores/transcriptStore";
import { CommitmentsTab } from "./CommitmentsTab";
import { ConfirmDialog } from "./ConfirmDialog";
import { LocalModelRow } from "./LocalModelRow";
import { MeetingBriefView } from "./MeetingBriefView";
import { MemoryPanel } from "./MemoryPanel";
import { SettingsDialog } from "./SettingsDialog";
import { TopBar } from "./TopBar";
import { TranscriptRail } from "./TranscriptRail";
import { UpcomingSection } from "./UpcomingSection";

const BASE_SETTINGS: Settings = {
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
  disclosure_notice:
    "I'm using a local AI note taker for this call. Let me know if you'd prefer I turn it off.",
  inbox_enabled: false,
  inbox_path: null,
  inbox_space: "",
  inbox_local_only: false,
  inbox_after_import: "leave",
};

const BASE_MEETING: Meeting = {
  id: "m1",
  title: "Weekly sync",
  created_at: "2026-01-05T09:00:00Z",
  duration_sec: 120,
  audio_path: "/tmp/m1.m4a",
  audio_expires_at: "2026-01-19T09:00:00Z",
  status: "ready",
  vault_path: "/vault/m1.md",
  local_only: false,
  space: "",
  audio_layout: "me_others",
};

function makeDetail(overrides: Partial<MeetingDetail> = {}): MeetingDetail {
  return {
    meeting: BASE_MEETING,
    raw_notes: "- raw note",
    enhanced_notes: null,
    segments: [],
    anchors: [],
    speakers: [],
    attendees: [],
    enhanced_origins: [],
    ...overrides,
  };
}

describe("Phase 2 UI", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    useAppStore.getState().resetForTests();
  });

  afterEach(() => {
    cleanup();
  });

  it("privacy switch saves the full settings object and is disabled while recording", async () => {
    invokeMock.mockImplementation(async (cmd: string, args?: { settings?: Settings }) => {
      if (cmd === "save_settings") return args?.settings;
      if (cmd === "list_meetings") return [BASE_MEETING];
      if (cmd === "memory_status") {
        return { chunks: 0, embedded: 0, mode: "keyword_only", reason: "Off" };
      }
      return undefined;
    });

    useAppStore.setState({ settings: BASE_SETTINGS });
    const { rerender } = render(<TopBar />);

    const toggle = screen.getByRole("switch", { name: /Local-Only/i });
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    expect((toggle as HTMLButtonElement).disabled).toBe(false);

    fireEvent.click(toggle);
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("save_settings", {
        settings: { ...BASE_SETTINGS, privacy_mode: "local_only" },
      });
    });

    useRecordingStore.getState().applyRecordingState({ meeting_id: "m1", elapsed_ms: 5_000 });
    rerender(<TopBar />);

    const disabledToggle = screen.getByRole("switch", { name: /Local-Only/i });
    expect((disabledToggle as HTMLButtonElement).disabled).toBe(true);
    expect(disabledToggle.getAttribute("title")).toContain("while recording");
  });

  it("cloud_blocked asks first, cancel sends nothing, and Send once repeats exactly one call with allowCloud: true", async () => {
    const enhanceCalls: Array<{ id: string; allowCloud: boolean }> = [];
    invokeMock.mockImplementation(async (cmd: string, args?: { id: string; allowCloud: boolean }) => {
      if (cmd === "enhance_notes") {
        enhanceCalls.push({ id: args!.id, allowCloud: args!.allowCloud });
        if (!args!.allowCloud) {
          throw { kind: "cloud_blocked", message: "Blocked" };
        }
        return makeDetail({ enhanced_notes: "- Summary [00:10]" });
      }
      return undefined;
    });

    useAppStore.setState({
      settings: { ...BASE_SETTINGS, privacy_mode: "local_only" },
      activeMeetingId: "m1",
      activeMeeting: BASE_MEETING,
    });

    await useAppStore.getState().enhanceNotes("m1");
    expect(enhanceCalls).toEqual([{ id: "m1", allowCloud: false }]);

    const dialog = useAppStore.getState().confirmDialog;
    expect(dialog).not.toBeNull();
    expect(dialog?.confirmLabel).toBe("Send once");
    expect(dialog?.destructive).toBe(false);
    expect(dialog?.body).toContain("api.anthropic.com");
    expect(dialog?.body).toContain("transcript and your notes");

    // Cancel path: sends nothing further.
    const { unmount } = render(
      <ConfirmDialog
        title={dialog!.title}
        body={dialog!.body}
        confirmLabel={dialog!.confirmLabel}
        destructive={dialog!.destructive}
        onConfirm={dialog!.onConfirm}
        onCancel={() => useAppStore.getState().setConfirmDialog(null)}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(enhanceCalls).toHaveLength(1);
    unmount();

    // Send once path: repeats exactly one call with allowCloud: true.
    await useAppStore.getState().enhanceNotes("m1");
    const retryDialog = useAppStore.getState().confirmDialog!;
    render(
      <ConfirmDialog
        title={retryDialog.title}
        body={retryDialog.body}
        confirmLabel={retryDialog.confirmLabel}
        destructive={retryDialog.destructive}
        onConfirm={retryDialog.onConfirm}
        onCancel={() => useAppStore.getState().setConfirmDialog(null)}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Send once" }));

    await waitFor(() => {
      expect(enhanceCalls).toEqual([
        { id: "m1", allowCloud: false },
        { id: "m1", allowCloud: false },
        { id: "m1", allowCloud: true },
      ]);
    });
  });

  it("askMemory handles cloud_blocked with Send once and keeps history limited to 4 turns", async () => {
    const askCalls: Array<{ question: string; historyLen: number; allowCloud: boolean }> = [];
    invokeMock.mockImplementation(
      async (
        cmd: string,
        args?: { question: string; history: unknown[]; allowCloud: boolean },
      ) => {
        if (cmd === "ask_memory") {
          askCalls.push({
            question: args!.question,
            historyLen: args!.history.length,
            allowCloud: args!.allowCloud,
          });
          if (!args!.allowCloud) {
            throw { kind: "cloud_blocked", message: "Blocked" };
          }
          return {
            text: "We decided on Friday.",
            citations: [],
            grounded: true,
            mode: "hybrid",
          };
        }
        return undefined;
      },
    );

    useAppStore.setState({
      settings: { ...BASE_SETTINGS, privacy_mode: "local_only" },
    });
    useMemoryStore.setState({
      messages: [1, 2, 3, 4, 5].map((n) => ({
        id: `prev-${n}`,
        question: `Q${n}`,
        answer: { text: `A${n}`, citations: [], grounded: true, mode: "hybrid" as const },
        error: null,
        pending: false,
        keepLocal: true,
        space: null,
      })),
    });

    await useMemoryStore.getState().ask("When is launch?");
    expect(askCalls).toEqual([{ question: "When is launch?", historyLen: 4, allowCloud: false }]);

    const dialog = useAppStore.getState().confirmDialog!;
    expect(dialog.confirmLabel).toBe("Send once");
    expect(dialog.body).toContain("the last turns of this conversation");
    expect(dialog.body).toContain("api.anthropic.com");

    await dialog.onConfirm();
    expect(askCalls).toEqual([
      { question: "When is launch?", historyLen: 4, allowCloud: false },
      { question: "When is launch?", historyLen: 4, allowCloud: true },
    ]);
  });

  it("MemoryPanel shows keyword-only, ungrounded states, audio citation seek (2 s lead-in clamped at 0), and no-audio path", async () => {
    invokeMock.mockImplementation(async (cmd: string, args?: { id?: string }) => {
      if (cmd === "memory_status") {
        return {
          chunks: 10,
          embedded: 0,
          mode: "keyword_only",
          reason: "No embedding model configured.",
        };
      }
      if (cmd === "list_commitments") return [];
      if (cmd === "get_meeting") {
        return makeDetail({
          meeting: {
            ...BASE_MEETING,
            id: args?.id ?? "m2",
            title: "Launch review",
            audio_path: args?.id === "m-no-audio" ? null : `/tmp/${args?.id}.m4a`,
          },
        });
      }
      return undefined;
    });

    useAppStore.setState({ activeRail: "memory", activeMeetingId: null, activeMeeting: null });
    useMemoryStore.setState({
      status: {
        chunks: 10,
        embedded: 0,
        mode: "keyword_only",
        reason: "No embedding model configured.",
      },
      messages: [
        {
          id: "m-msg-1",
          question: "Launch timing?",
          answer: {
            text: "Early [[0]], near start [[1]], no audio [[2]].",
            citations: [
              {
                meeting_id: "m2",
                meeting_title: "Launch review",
                created_at: "2026-01-05T09:00:00Z",
                start_ms: 10_000,
                has_audio: true,
              },
              {
                meeting_id: "m2",
                meeting_title: "Launch review",
                created_at: "2026-01-05T09:00:00Z",
                start_ms: 1_000,
                has_audio: true,
              },
              {
                meeting_id: "m-no-audio",
                meeting_title: "Archived sync",
                created_at: "2026-01-01T09:00:00Z",
                start_ms: 15_000,
                has_audio: false,
              },
            ],
            grounded: true,
            mode: "keyword_only",
          },
          error: null,
          pending: false,
          keepLocal: true,
          space: null,
        },
        {
          id: "m-msg-2",
          question: "Unrelated question?",
          answer: {
            text: "Nothing relevant was found in your meetings.",
            citations: [],
            grounded: false,
            mode: "keyword_only",
          },
          error: null,
          pending: false,
          keepLocal: true,
          space: null,
        },
      ],
    });

    render(<MemoryPanel />);
    expect(screen.getByText("Keyword search only")).toBeTruthy();
    expect(screen.getByText("No embedding model configured.")).toBeTruthy();
    expect(screen.getByText("Nothing relevant was found in your meetings.")).toBeTruthy();

    fireEvent.click(screen.getByRole("link", { name: /Launch review @ 00:10/ }));
    await waitFor(() => {
      expect(usePlayerStore.getState().request).toMatchObject({
        meetingId: "m2",
        startMs: 10_000,
        seekMs: 8_000,
      });
    });
    expect(useAppStore.getState().activeRail).toBe("memory");

    fireEvent.keyDown(screen.getByRole("link", { name: /Launch review @ 00:01/ }), { key: "Enter" });
    await waitFor(() => {
      expect(usePlayerStore.getState().request).toMatchObject({
        meetingId: "m2",
        startMs: 1_000,
        seekMs: 0,
      });
    });

    fireEvent.click(screen.getByRole("link", { name: /Archived sync @ 00:15/ }));
    await waitFor(() => {
      expect(useAppStore.getState().activeRail).toBe("transcript");
      expect(useTranscriptStore.getState().transcriptNotice).toContain("no longer kept");
      expect(useTranscriptStore.getState().pendingScrollMs).toBe(15_000);
    });
  });

  it("TranscriptRail handles speaker confirm, dismiss, undo, name as new, and two existing people with the same name", async () => {
    const people: Speaker[] = [
      { id: "sp-1", name: "Ana", voiceprints: 1, meetings: 4 },
      { id: "sp-2", name: "Ana", voiceprints: 0, meetings: 1 },
    ];
    let currentSpeakers: MeetingSpeaker[] = [
      {
        label: "Speaker 1",
        speaker_id: "sp-1",
        speaker_name: "Ana",
        state: "suggested",
        score: 0.8,
      },
      {
        label: "Speaker 2",
        speaker_id: "sp-2",
        speaker_name: "Ana",
        state: "auto",
        score: 0.88,
      },
    ];

    invokeMock.mockImplementation(
      async (cmd: string, args?: { label?: string; target?: unknown }) => {
        if (cmd === "list_speakers") return people;
        if (cmd === "assign_speaker") {
          const target = args?.target as { kind: string; speaker_id?: string; name?: string };
          currentSpeakers = currentSpeakers.map((s) =>
            s.label === args?.label
              ? {
                  ...s,
                  speaker_id: target.speaker_id ?? "sp-new",
                  speaker_name: target.name ?? "Ana",
                  state: "confirmed",
                }
              : s,
          );
          if (!currentSpeakers.some((s) => s.label === args?.label)) {
            currentSpeakers = [
              ...currentSpeakers,
              {
                label: args!.label!,
                speaker_id: target.speaker_id ?? "sp-new",
                speaker_name: target.name ?? "Ana",
                state: "confirmed",
                score: null,
              },
            ];
          }
          return currentSpeakers;
        }
        if (cmd === "dismiss_speaker") {
          currentSpeakers = currentSpeakers.map((s) =>
            s.label === args?.label ? { ...s, state: "dismissed" } : s,
          );
          return currentSpeakers;
        }
        if (cmd === "clear_speaker") {
          currentSpeakers = currentSpeakers.map((s) =>
            s.label === args?.label
              ? { ...s, speaker_id: null, speaker_name: null, state: "unknown" }
              : s,
          );
          return currentSpeakers;
        }
        return undefined;
      },
    );

    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: BASE_MEETING,
      activeRail: "transcript",
      speakers: currentSpeakers,
      knownSpeakers: people,
    });
    useTranscriptStore.getState().setMeetingTranscript("m1", [
      {
        id: "seg-1",
        meeting_id: "m1",
        track: "others",
        speaker_label: "Speaker 1",
        start_ms: 1_000,
        end_ms: 2_000,
        text: "First line",
        is_final: true,
      },
      {
        id: "seg-2",
        meeting_id: "m1",
        track: "others",
        speaker_label: "Speaker 2",
        start_ms: 3_000,
        end_ms: 4_000,
        text: "Second line",
        is_final: true,
      },
      {
        id: "seg-3",
        meeting_id: "m1",
        track: "others",
        speaker_label: "Others",
        start_ms: 5_000,
        end_ms: 6_000,
        text: "Unmatched voice",
        is_final: true,
      },
    ]);

    render(<TranscriptRail />);

    // Confirm suggested
    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("assign_speaker", {
        meetingId: "m1",
        label: "Speaker 1",
        target: { kind: "existing", speaker_id: "sp-1" },
      });
    });

    // Undo auto-matched
    fireEvent.click(screen.getByRole("button", { name: "Undo" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("clear_speaker", {
        meetingId: "m1",
        label: "Speaker 2",
      });
    });

    // Name leftover "Others" using the second "Ana" by id
    fireEvent.click(screen.getByRole("button", { name: "Others" }));
    const anaButtons = screen.getAllByRole("button", { name: /Ana.*1 meeting/ });
    fireEvent.click(anaButtons[0]!);
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("assign_speaker", {
        meetingId: "m1",
        label: "Others",
        target: { kind: "existing", speaker_id: "sp-2" },
      });
    });

    // Name Speaker 2 as a new person
    fireEvent.click(screen.getByRole("button", { name: "Speaker 2" }));
    fireEvent.change(screen.getByPlaceholderText("Type a name…"), { target: { value: "Devon" } });
    fireEvent.click(screen.getByRole("button", { name: "Add Devon as a new person" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("assign_speaker", {
        meetingId: "m1",
        label: "Speaker 2",
        target: { kind: "new", name: "Devon" },
      });
    });

    // Dismiss suggestion
    act(() => {
      useAppStore.setState({
        speakers: [
          {
            label: "Speaker 1",
            speaker_id: "sp-1",
            speaker_name: "Ana",
            state: "suggested",
            score: 0.8,
          },
        ],
      });
    });
    fireEvent.click(await screen.findByRole("button", { name: "Dismiss" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("dismiss_speaker", {
        meetingId: "m1",
        label: "Speaker 1",
      });
    });
  });

  it("CommitmentsTab toggles immediately and rolls back with error on failure", async () => {
    const item: Commitment = {
      id: "c1",
      meeting_id: "m1",
      meeting_title: "Weekly sync",
      owner: "Ana",
      text: "Send budget sheet",
      due_hint: "Tomorrow",
      timestamp_ms: 10_000,
      status: "open",
      created_at: "2026-01-05T09:00:00Z",
    };

    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "set_commitment_status") {
        throw { kind: "storage", message: "Disk full" };
      }
      return undefined;
    });

    useAppStore.setState({ activeMeetingId: "m1", activeMeeting: BASE_MEETING });
    useMemoryStore.setState({
      meetingCommitments: [item],
      openCommitments: [item],
      meetingCommitmentsId: "m1",
    });

    render(<CommitmentsTab />);
    const checkbox = screen.getByRole("checkbox", { name: "Send budget sheet" }) as HTMLInputElement;
    expect(checkbox.checked).toBe(false);

    fireEvent.click(checkbox);

    await waitFor(() => {
      expect(screen.getByRole("alert").textContent).toContain("Disk full");
    });
    expect(checkbox.checked).toBe(false);
    expect(useMemoryStore.getState().openCommitments).toHaveLength(1);
    expect(useMemoryStore.getState().meetingCommitments[0]?.status).toBe("open");
  });

  it("UpcomingSection renders not_determined, denied, and empty states", () => {
    useAgendaStore.setState({ permission: "not_determined", events: [] });
    const { rerender } = render(<UpcomingSection />);
    expect(screen.getByText("Show upcoming meetings from your calendar.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Allow access" })).toBeTruthy();

    useAgendaStore.setState({ permission: "denied", events: [] });
    rerender(<UpcomingSection />);
    expect(screen.getByText(/Calendar access is turned off/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Open Calendar settings" })).toBeTruthy();

    useAgendaStore.setState({ permission: "granted", events: [] });
    rerender(<UpcomingSection />);
    expect(screen.getByText("Nothing in the next 24 hours.")).toBeTruthy();
  });

  it("MeetingBriefView shows history and no-history states and passes event id on Start meeting", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "start_recording") return BASE_MEETING;
      if (cmd === "get_meeting") return makeDetail();
      return undefined;
    });

    const baseBrief: MeetingBrief = {
      event: {
        id: "ev-1",
        series_id: "ser-1",
        title: "Design review",
        starts_at: "2026-01-06T10:00:00Z",
        ends_at: "2026-01-06T10:30:00Z",
        calendar_name: "Work",
        attendees: [{ name: "Ana", email: "ana@example.com" }],
        join_service: null,
      },
      past_meetings: [],
      open_commitments: [],
    };

    useAgendaStore.setState({ selectedEventId: "ev-1", activeBrief: baseBrief });
    const { rerender } = render(<MeetingBriefView />);
    expect(screen.getByText("There is no history with these people yet.")).toBeTruthy();

    useAgendaStore.setState({
      activeBrief: {
        ...baseBrief,
        past_meetings: [
          {
            meeting_id: "m0",
            title: "Last design review",
            created_at: "2025-12-30T10:00:00Z",
            reason: "same_series",
            excerpt: "We agreed to cut the extra step.",
          },
        ],
      },
    });
    rerender(<MeetingBriefView />);
    expect(screen.getByText("We agreed to cut the extra step.")).toBeTruthy();
    expect(screen.getByText("Same recurring meeting")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Start meeting" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("start_recording", {
        title: null,
        eventId: "ev-1",
        space: null,
      });
    });
  });

  it("LocalModelRow renders not_installed, downloading, installed, cancel, and error states", () => {
    const onDownload = vi.fn();
    const onCancel = vi.fn();
    const onDelete = vi.fn();
    const baseModel: ModelInfo = {
      id: "whisper_base",
      name: "Whisper Base",
      description: "Fast local transcription",
      size_bytes: 60 * 1024 * 1024,
      attribution: "OpenAI (MIT)",
      status: { state: "not_installed" },
    };

    const { rerender } = render(
      <ul>
        <LocalModelRow
          model={baseModel}
          onDownload={onDownload}
          onCancel={onCancel}
          onDelete={onDelete}
        />
      </ul>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Download" }));
    expect(onDownload).toHaveBeenCalledWith("whisper_base");

    rerender(
      <ul>
        <LocalModelRow
          model={{ ...baseModel, status: { state: "downloading", received_bytes: 31_000_000 } }}
          progress={{
            id: "whisper_base",
            received_bytes: 31_000_000,
            total_bytes: 60_000_000,
            status: { state: "downloading", received_bytes: 31_000_000 },
            message: null,
          }}
          onDownload={onDownload}
          onCancel={onCancel}
          onDelete={onDelete}
        />
      </ul>,
    );
    expect(screen.getByRole("progressbar")).toBeTruthy();
    expect(screen.getByText("31 of 60 MB")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onCancel).toHaveBeenCalledWith("whisper_base");

    rerender(
      <ul>
        <LocalModelRow
          model={{ ...baseModel, status: { state: "installed" } }}
          error="Checksum mismatch"
          onDownload={onDownload}
          onCancel={onCancel}
          onDelete={onDelete}
        />
      </ul>,
    );
    expect(screen.getByText("Installed")).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toBe("Checksum mismatch");
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    expect(onDelete).toHaveBeenCalledWith("whisper_base");
  });

  it("SettingsDialog keeps unsaved edits across all four tabs and saves the full settings object", async () => {
    invokeMock.mockImplementation(async (cmd: string, args?: { settings?: Settings }) => {
      if (cmd === "save_settings") return args?.settings;
      if (cmd === "list_models") return [];
      if (cmd === "list_speakers") return [];
      if (cmd === "list_meetings") return [];
      if (cmd === "memory_status") {
        return { chunks: 1310, embedded: 1204, mode: "hybrid", reason: null };
      }
      if (cmd === "get_calendar_permission") return "granted";
      if (cmd === "upcoming_events") return [];
      return undefined;
    });

    useAppStore.setState({
      settings: BASE_SETTINGS,
      secretsStatus: { deepgram: false, anthropic: false, openai_compatible: false, embeddings: false },
      settingsOpen: true,
      settingsTab: "general",
    });
    useMemoryStore.setState({
      status: { chunks: 1310, embedded: 1204, mode: "hybrid", reason: null },
    });

    render(<SettingsDialog />);

    // Edit General tab
    fireEvent.click(await screen.findByLabelText("30 days"));

    // Switch to Transcription tab and edit
    fireEvent.click(screen.getByRole("tab", { name: "Transcription" }));
    fireEvent.click(await screen.findByLabelText(/Local-Only Private/));
    fireEvent.change(screen.getByLabelText("Deepgram model"), { target: { value: "nova-2" } });

    // Switch to AI tab and edit
    fireEvent.click(screen.getByRole("tab", { name: "AI" }));
    fireEvent.change(await screen.findByLabelText("Embedding provider"), { target: { value: "ollama" } });
    fireEvent.change(screen.getByLabelText("Embedding model"), {
      target: { value: "nomic-embed-text" },
    });
    expect(screen.getByText("1,204 of 1,310 passages ready")).toBeTruthy();

    // Switch to People tab and back
    fireEvent.click(screen.getByRole("tab", { name: "People" }));
    expect(await screen.findByText(/stay on this Mac/)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("save_settings", {
        settings: {
          ...BASE_SETTINGS,
          audio_retention: "days_30",
          privacy_mode: "local_only",
          stt_model: "nova-2",
          embedding_provider: "ollama",
          embedding_model: "nomic-embed-text",
        },
      });
    });
  });

  it("modelStore applies model-progress message as an error for that model only", () => {
    useModelStore.setState({
      models: [
        {
          id: "whisper_base",
          name: "Whisper Base",
          description: "Fast",
          size_bytes: 60,
          attribution: "MIT",
          status: { state: "downloading", received_bytes: 10 },
        },
        {
          id: "whisper_small",
          name: "Whisper Small",
          description: "Better",
          size_bytes: 120,
          attribution: "MIT",
          status: { state: "not_installed" },
        },
      ],
    });

    useModelStore.getState().applyProgress({
      id: "whisper_base",
      received_bytes: 10,
      total_bytes: 60,
      status: { state: "not_installed" },
      message: "Network dropped",
    });

    expect(useModelStore.getState().errorsById.whisper_base).toBe("Network dropped");
    expect(useModelStore.getState().errorsById.whisper_small).toBeUndefined();
    expect(useModelStore.getState().models[0]?.status.state).toBe("not_installed");
    expect(useModelStore.getState().models[1]?.status.state).toBe("not_installed");
  });
});
