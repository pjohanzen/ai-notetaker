import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Meeting, MeetingDetail, MeetingDetection, Settings } from "../types/ipc";

const invokeMock = vi.fn();
let closeHandler: ((event: { preventDefault: () => void }) => Promise<void>) | null = null;
const closeSpy = vi.fn(() => Promise.resolve());
const destroySpy = vi.fn(() => Promise.resolve());

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: () => Promise.resolve(() => {}),
  }),
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    onCloseRequested: (handler: (event: { preventDefault: () => void }) => Promise<void>) => {
      closeHandler = handler;
      return Promise.resolve(() => {
        closeHandler = null;
      });
    },
    close: () => closeSpy(),
    destroy: () => destroySpy(),
  }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(() => Promise.resolve(null)),
}));

import { useBackendEvents } from "../hooks/useBackendEvents";
import { useAppStore } from "../stores/appStore";
import { useDetectStore } from "../stores/detectStore";
import { useRecordingStore } from "../stores/recordingStore";
import { CopyMenu } from "./CopyMenu";
import { InlineStatusBar } from "./InlineStatusBar";
import { NotesEditor } from "./NotesEditor";
import { SettingsDialog } from "./SettingsDialog";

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

function makeMeeting(id: string, title = "Weekly sync"): Meeting {
  return {
    id,
    title,
    created_at: "2026-01-05T09:00:00Z",
    duration_sec: 120,
    audio_path: `/tmp/${id}.m4a`,
    audio_expires_at: "2026-01-19T09:00:00Z",
    status: "ready",
    vault_path: `/vault/${id}.md`,
    local_only: false,
    space: "",
    audio_layout: "me_others",
  };
}

function CloseHarness() {
  useBackendEvents(() => {});
  return null;
}

function makeDetail(id: string, rawNotes: string): MeetingDetail {
  return {
    meeting: makeMeeting(id),
    raw_notes: rawNotes,
    enhanced_notes: null,
    segments: [],
    anchors: [],
    speakers: [],
    attendees: [],
    enhanced_origins: [],
  };
}

describe("QA-2: Phase 3.5 behaviour and adversarial attacks", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    closeHandler = null;
    closeSpy.mockReset();
    destroySpy.mockReset();
    useAppStore.getState().resetForTests();
  });

  afterEach(() => {
    cleanup();
  });

  it("vault-meeting-updated for another meeting changes nothing open", async () => {
    useAppStore.setState({
      meetings: [makeMeeting("m1", "Open meeting"), makeMeeting("m2", "Other meeting")],
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1", "Open meeting"),
      rawNotes: "my open notes",
      savedRawNotes: "my open notes",
      isDirty: true,
      externalConflict: false,
    });

    await useAppStore.getState().handleVaultMeetingUpdated({
      meeting_id: "m2",
      change: "modified",
      title_changed: true,
      raw_changed: true,
      enhanced_changed: true,
      meeting: makeMeeting("m2", "Other renamed"),
    });

    const state = useAppStore.getState();
    expect(state.activeMeetingId).toBe("m1");
    expect(state.activeMeeting?.title).toBe("Open meeting");
    expect(state.rawNotes).toBe("my open notes");
    expect(state.externalConflict).toBe(false);
    expect(state.meetings.find((m) => m.id === "m2")?.title).toBe("Other renamed");
    expect(invokeMock).not.toHaveBeenCalledWith("get_meeting", expect.anything());
  });

  it("two quick outside updates while dirty open one banner, and Keep mine followed by another edit re-opens it", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "save_raw_notes") return undefined;
      return undefined;
    });

    useAppStore.setState({
      meetings: [makeMeeting("m1")],
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      rawNotes: "dirty text",
      savedRawNotes: "base",
      isDirty: true,
      notesVersion: 1,
    });

    render(<InlineStatusBar />);

    const update = {
      meeting_id: "m1",
      change: "modified" as const,
      title_changed: false,
      raw_changed: true,
      enhanced_changed: false,
      meeting: makeMeeting("m1"),
    };

    await act(async () => {
      await Promise.all([
        useAppStore.getState().handleVaultMeetingUpdated(update),
        useAppStore.getState().handleVaultMeetingUpdated(update),
      ]);
    });

    expect(screen.getAllByText("This meeting's notes were changed in another app.")).toHaveLength(1);

    // Keep mine clears the banner
    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    await waitFor(() => {
      expect(useAppStore.getState().externalConflict).toBe(false);
    });
    expect(screen.queryByText("This meeting's notes were changed in another app.")).toBeNull();

    // Another local edit + another outside edit opens the banner again
    act(() => {
      useAppStore.getState().updateRawNotes("dirty text 2", []);
    });
    await act(async () => {
      await useAppStore.getState().handleVaultMeetingUpdated(update);
    });
    expect(screen.getAllByText("This meeting's notes were changed in another app.")).toHaveLength(1);
  });

  it("a conflict rejection never shows Saved in NotesEditor", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "save_raw_notes") {
        throw { kind: "conflict", message: "This meeting's notes were changed in another app." };
      }
      return undefined;
    });

    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      rawNotes: "my edit",
      savedRawNotes: "old",
      isDirty: true,
      notesVersion: 1,
      saveStatus: "idle",
    });

    render(<NotesEditor />);
    const ok = await useAppStore.getState().flushRawNotes();
    expect(ok).toBe(false);
    expect(useAppStore.getState().saveStatus).toBe("error");
    expect(useAppStore.getState().externalConflict).toBe(true);
    expect(screen.getByRole("status").textContent).not.toBe("Saved");
    expect(screen.getByRole("status").textContent).toContain("changed in another app");
  });

  it("enhanceNotes refuses while conflict banner is open and never drops unsaved text", async () => {
    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      rawNotes: "precious text",
      savedRawNotes: "old",
      isDirty: true,
      externalConflict: true,
    });

    await useAppStore.getState().enhanceNotes("m1");
    expect(invokeMock).not.toHaveBeenCalledWith("enhance_notes", expect.anything());
    expect(useAppStore.getState().noticeError).toBe("Choose Reload or Keep mine first.");
    expect(useAppStore.getState().rawNotes).toBe("precious text");
  });

  it("detection while recording stays hidden, and Snooze/Dismiss failures show a notice while keeping the line", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "snooze_meeting_detection") {
        throw { kind: "storage", message: "Snooze backend failed" };
      }
      if (cmd === "dismiss_meeting_detection") {
        throw { kind: "storage", message: "Dismiss backend failed" };
      }
      return undefined;
    });

    const det: MeetingDetection = {
      id: "det-1",
      started_at: "2026-01-05T09:00:00Z",
      app_name: "Zoom",
      event: null,
    };

    // Detected while recording -> hidden
    useRecordingStore.getState().applyRecordingState({ meeting_id: "m1", elapsed_ms: 1000 });
    useDetectStore.getState().setDetection(det);
    const { rerender } = render(<InlineStatusBar />);
    expect(screen.queryByText("Meeting in progress in Zoom")).toBeNull();

    // Stop recording -> visible
    act(() => {
      useRecordingStore.getState().applyRecordingState({ meeting_id: null, elapsed_ms: 0 });
    });
    rerender(<InlineStatusBar />);
    expect(screen.getByText("Meeting in progress in Zoom")).toBeTruthy();

    // Snooze fails -> notice appears, detection line stays
    fireEvent.click(screen.getByRole("button", { name: "Snooze 30 min" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Snooze backend failed");
    expect(screen.getByText("Meeting in progress in Zoom")).toBeTruthy();

    // Dismiss fails -> notice appears, detection line stays
    fireEvent.click(screen.getAllByRole("button", { name: "Dismiss" })[1]!);
    expect((await screen.findByRole("alert")).textContent).toContain("Dismiss backend failed");
    expect(screen.getByText("Meeting in progress in Zoom")).toBeTruthy();
  });

  it("closing with tray_enabled=false and keep_running_in_tray=true treats keep-running as off and flushes dirty notes", async () => {
    const saves: string[] = [];
    invokeMock.mockImplementation(async (cmd: string, args?: { rawNotes?: string }) => {
      if (cmd === "save_raw_notes") saves.push(args?.rawNotes ?? "");
      return undefined;
    });

    useAppStore.setState({
      settings: { ...BASE_SETTINGS, tray_enabled: false, keep_running_in_tray: true },
      activeMeetingId: "m1",
      rawNotes: "unsaved before quit",
      savedRawNotes: "old",
      isDirty: true,
      notesVersion: 1,
    });

    const { unmount } = render(<CloseHarness />);
    const preventDefault = vi.fn();
    await closeHandler!({ preventDefault });

    expect(saves).toEqual(["unsaved before quit"]);
    expect(preventDefault).not.toHaveBeenCalled();
    expect(destroySpy).not.toHaveBeenCalled();
    unmount();
  });

  it("leaveNotes loops to save text typed while a previous save is in flight before closing", async () => {
    let resolveFirst: (() => void) | null = null;
    const saves: Array<[string, string]> = [];
    invokeMock.mockImplementation((cmd: string, args?: { rawNotes?: string; baseRawNotes?: string }) => {
      if (cmd === "save_raw_notes") {
        saves.push([args?.rawNotes ?? "", args?.baseRawNotes ?? ""]);
        if (saves.length === 1) {
          return new Promise<void>((resolve) => {
            resolveFirst = resolve;
          });
        }
      }
      return Promise.resolve(undefined);
    });

    useAppStore.setState({
      settings: { ...BASE_SETTINGS, keep_running_in_tray: false },
      activeMeetingId: "m1",
      rawNotes: "first draft",
      savedRawNotes: "initial",
      isDirty: true,
      notesVersion: 1,
    });

    const { unmount } = render(<CloseHarness />);
    const preventDefault = vi.fn();
    const closing = closeHandler!({ preventDefault });

    await waitFor(() => {
      expect(resolveFirst).not.toBeNull();
    });
    // User types while first save is still in flight
    useAppStore.getState().updateRawNotes("second draft", []);
    resolveFirst!();
    await closing;

    expect(saves).toEqual([
      ["first draft", "initial"],
      ["second draft", "first draft"],
    ]);
    expect(preventDefault).not.toHaveBeenCalled();
    unmount();
  });

  it("CopyMenu keyboard flow: focus Copy, More, open choices, Escape returns focus to More, cancelled export shows nothing", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "copy_note") return undefined;
      if (cmd === "export_note") return null;
      return undefined;
    });

    render(<CopyMenu meetingId="m1" source={{ kind: "enhanced" }} />);

    const copyBtn = screen.getByRole("button", { name: "Copy" });
    const moreBtn = screen.getByRole("button", { name: "More copy options" });

    copyBtn.focus();
    expect(document.activeElement).toBe(copyBtn);
    fireEvent.click(copyBtn);
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("copy_note", {
        meetingId: "m1",
        source: { kind: "enhanced" },
        format: "rich",
      });
    });

    moreBtn.focus();
    expect(document.activeElement).toBe(moreBtn);
    fireEvent.click(moreBtn);
    const mdBtn = screen.getByRole("button", { name: "Copy Markdown" });
    const exportBtn = screen.getByRole("button", { name: "Export .md file…" });
    expect(mdBtn).toBeTruthy();
    expect(exportBtn).toBeTruthy();

    exportBtn.focus();
    fireEvent.keyDown(exportBtn, { key: "Escape" });
    expect(moreBtn.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(moreBtn);

    // Cancelled export shows no status line
    fireEvent.click(moreBtn);
    fireEvent.click(screen.getByRole("button", { name: "Export .md file…" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("export_note", {
        meetingId: "m1",
        source: { kind: "enhanced" },
      });
    });
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("SettingsDialog keeps dialog open when hotkey save fails and displays alert", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "save_settings") {
        throw { kind: "invalid_input", message: "Hotkey ⌃⌥R is already registered by another app." };
      }
      if (cmd === "list_models" || cmd === "list_speakers" || cmd === "list_upcoming_events") {
        return [];
      }
      if (cmd === "memory_status") return { chunks: 0, embedded: 0, mode: "keyword_only", reason: "Off" };
      if (cmd === "get_calendar_permission") return "not_determined";
      return undefined;
    });

    useAppStore.setState({
      settings: BASE_SETTINGS,
      settingsOpen: true,
      settingsTab: "general",
    });

    render(<SettingsDialog />);
    const select = await screen.findByLabelText("Start or stop recording from anywhere");
    fireEvent.change(select, { target: { value: "ctrl_option_r" } });
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));

    expect((await screen.findByRole("alert")).textContent).toContain(
      "Hotkey ⌃⌥R is already registered by another app.",
    );
    expect(useAppStore.getState().settingsOpen).toBe(true);
    expect(screen.getByRole("dialog")).toBeTruthy();
  });

  it("two quick clicks on CopyMenu Copy start only one copy_note call", async () => {
    const resolvers: Array<() => void> = [];
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "copy_note") {
        return new Promise<void>((resolve) => {
          resolvers.push(resolve);
        });
      }
      return Promise.resolve(undefined);
    });

    render(<CopyMenu meetingId="m1" source={{ kind: "enhanced" }} />);
    const copyBtn = screen.getByRole("button", { name: "Copy" });

    fireEvent.click(copyBtn);
    fireEvent.click(copyBtn);

    expect(invokeMock.mock.calls.filter(([cmd]) => cmd === "copy_note")).toHaveLength(1);
    for (const r of resolvers) r();
  });

  // --- Bugs found by QA-2, fixed since ---

  it("QA-2 finding 1: selectMeeting switches activeMeetingId before getMeeting resolves, so typing during a slow or failed switch writes m1 notes into m2", async () => {
    let rejectRead: ((err: unknown) => void) | null = null;
    const savedCalls: Array<{ id: string; rawNotes: string }> = [];

    invokeMock.mockImplementation((cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "get_meeting") {
        return new Promise<MeetingDetail>((_, reject) => {
          rejectRead = reject;
        });
      }
      if (cmd === "save_raw_notes") {
        savedCalls.push({ id: String(args?.id), rawNotes: String(args?.rawNotes) });
        return Promise.resolve(undefined);
      }
      return Promise.resolve(undefined);
    });

    useAppStore.setState({
      meetings: [makeMeeting("m1", "First"), makeMeeting("m2", "Second")],
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1", "First"),
      rawNotes: "first meeting text",
      savedRawNotes: "first meeting text",
      isDirty: false,
    });

    const switching = useAppStore.getState().selectMeeting("m2");
    await waitFor(() => {
      expect(rejectRead).not.toBeNull();
    });
    rejectRead!({ kind: "storage", message: "Could not read m2" });
    await switching;

    // m1 is still displayed on screen (activeMeeting is m1, rawNotes is m1's text),
    // so editing and saving must save to m1, never to m2!
    useAppStore.getState().updateRawNotes("first meeting text edited", []);
    await useAppStore.getState().flushRawNotes();

    expect(savedCalls).toEqual([{ id: "m1", rawNotes: "first meeting text edited" }]);
  });

  it("QA-2 finding 2: meeting-detection-cleared arriving before meeting-detected for the same id does not show a stale banner", () => {
    useDetectStore.getState().clearDetection("det-race");
    useDetectStore.getState().setDetection({
      id: "det-race",
      started_at: "2026-01-05T09:00:00Z",
      app_name: "Zoom",
      event: null,
    });

    expect(useDetectStore.getState().detection).toBeNull();
  });

  it("QA-2 finding 3: in-flight save resolving after vault-meeting-updated sets externalConflict must not show Saved while banner is open", async () => {
    let resolveSave: (() => void) | null = null;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "save_raw_notes") {
        return new Promise<void>((resolve) => {
          resolveSave = resolve;
        });
      }
      return Promise.resolve(undefined);
    });

    useAppStore.setState({
      meetings: [makeMeeting("m1")],
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      rawNotes: "my draft",
      savedRawNotes: "initial",
      isDirty: true,
      notesVersion: 1,
    });

    const saving = useAppStore.getState().flushRawNotes();
    await waitFor(() => {
      expect(resolveSave).not.toBeNull();
    });

    // Outside edit arrives while save is in flight
    await useAppStore.getState().handleVaultMeetingUpdated({
      meeting_id: "m1",
      change: "modified",
      title_changed: false,
      raw_changed: true,
      enhanced_changed: false,
      meeting: makeMeeting("m1"),
    });

    resolveSave!();
    await saving;

    expect(useAppStore.getState().externalConflict).toBe(true);
    expect(useAppStore.getState().saveStatus).not.toBe("saved");
  });

  it("text typed while the next meeting is read is saved to the meeting it was typed in", async () => {
    let answer: ((detail: MeetingDetail) => void) | null = null;
    const saves: unknown[] = [];
    invokeMock.mockImplementation((cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "get_meeting") {
        return new Promise<MeetingDetail>((resolve) => {
          answer = resolve;
        });
      }
      if (cmd === "save_raw_notes") saves.push([args?.id, args?.rawNotes, args?.baseRawNotes]);
      return Promise.resolve(undefined);
    });
    useAppStore.setState({
      meetings: [makeMeeting("m1", "First"), makeMeeting("m2", "Second")],
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1", "First"),
      rawNotes: "first",
      savedRawNotes: "first",
    });

    const switching = useAppStore.getState().selectMeeting("m2");
    await waitFor(() => {
      expect(answer).not.toBeNull();
    });
    useAppStore.getState().updateRawNotes("first, and more", []);
    answer!(makeDetail("m2", "second"));
    await switching;

    expect(saves).toEqual([["m1", "first, and more", "first"]]);
    expect(useAppStore.getState().activeMeetingId).toBe("m2");
    expect(useAppStore.getState().rawNotes).toBe("second");
  });

  it("choosing the open meeting again stops another one still being read", async () => {
    let answer: ((detail: MeetingDetail) => void) | null = null;
    invokeMock.mockImplementation((cmd: string) =>
      cmd === "get_meeting"
        ? new Promise<MeetingDetail>((resolve) => {
            answer = resolve;
          })
        : Promise.resolve(undefined),
    );
    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1", "First"),
      rawNotes: "first",
      savedRawNotes: "first",
    });

    const switching = useAppStore.getState().selectMeeting("m2");
    await waitFor(() => {
      expect(answer).not.toBeNull();
    });
    await useAppStore.getState().selectMeeting("m1");
    answer!(makeDetail("m2", "second"));
    await switching;

    expect(useAppStore.getState().activeMeetingId).toBe("m1");
    expect(useAppStore.getState().rawNotes).toBe("first");
    expect(useAppStore.getState().loadingMeetingDetail).toBe(false);
  });
});
