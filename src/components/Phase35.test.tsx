import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  Meeting,
  MeetingDetail,
  MeetingDetection,
  Recipe,
  RecipeRun,
  Settings,
} from "../types/ipc";

const invokeMock = vi.fn();
const listeners = new Map<string, Array<(event: { payload: unknown }) => void>>();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, cb: (event: { payload: unknown }) => void) => {
    const list = listeners.get(name) ?? [];
    list.push(cb);
    listeners.set(name, list);
    return Promise.resolve(() => {
      const current = listeners.get(name) ?? [];
      listeners.set(
        name,
        current.filter((fn) => fn !== cb),
      );
    });
  }),
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: () => Promise.resolve(() => {}),
  }),
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    onCloseRequested: () => Promise.resolve(() => {}),
    close: () => Promise.resolve(),
    destroy: () => Promise.resolve(),
  }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(() => Promise.resolve(null)),
}));

import { useAutosave, AUTOSAVE_DELAY_MS } from "../hooks/useAutosave";
import { useAppStore } from "../stores/appStore";
import { useDetectStore } from "../stores/detectStore";
import { usePlayerStore } from "../stores/playerStore";
import { useRecordingStore } from "../stores/recordingStore";
import { useWorkflowStore } from "../stores/workflowStore";
import { AppShell } from "./AppShell";
import { CopyMenu } from "./CopyMenu";
import { InlineStatusBar } from "./InlineStatusBar";
import { NotesEditor } from "./NotesEditor";
import { RecipesTab } from "./RecipesTab";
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

function makeDetail(
  id: string,
  rawNotes: string,
  enhancedNotes: string | null = null,
  title = "Weekly sync",
): MeetingDetail {
  return {
    meeting: makeMeeting(id, title),
    raw_notes: rawNotes,
    enhanced_notes: enhancedNotes,
    segments: [],
    anchors: [],
    speakers: [],
    attendees: [],
    enhanced_origins: [],
  };
}

function emitEvent(name: string, payload: unknown): void {
  for (const cb of listeners.get(name) ?? []) {
    cb({ payload });
  }
}

function defaultMock(cmd: string, args?: Record<string, unknown>): unknown {
  if (cmd === "get_settings") return BASE_SETTINGS;
  if (cmd === "secrets_status") {
    return { deepgram: true, anthropic: true, openai_compatible: false, embeddings: false };
  }
  if (cmd === "get_permissions") return { microphone: "granted", system_audio: "granted" };
  if (cmd === "list_meetings") return [makeMeeting("m1")];
  if (cmd === "recording_state") return { meeting_id: null, elapsed_ms: 0 };
  if (cmd === "get_meeting") return makeDetail("m1", "initial raw", "Summary [00:05]");
  if (cmd === "list_models") return [];
  if (cmd === "memory_status") {
    return { chunks: 0, embedded: 0, mode: "keyword_only", reason: "Off" };
  }
  if (cmd === "list_commitments") return [];
  if (cmd === "list_speakers") return [];
  if (cmd === "get_calendar_permission") return "not_determined";
  if (cmd === "meeting_detection") return null;
  if (cmd === "save_settings") return args?.settings;
  if (cmd === "list_recipes") return [];
  if (cmd === "list_recipe_runs") return [];
  if (cmd === "list_webhooks") return [];
  return undefined;
}

describe("Phase 3.5 UI and stores", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    listeners.clear();
    useAppStore.getState().resetForTests();
    vi.useRealTimers();
  });

  afterEach(() => {
    cleanup();
    vi.useRealTimers();
  });

  it("lazy parts in AppShell: Settings opens and saves new fields, delete confirms, EnhancedNotes citation plays", async () => {
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "delete_meeting") return undefined;
      return defaultMock(cmd, args);
    });

    render(<AppShell />);
    const meetingBtn = await screen.findByRole("button", { name: /^Weekly sync/i });
    fireEvent.click(meetingBtn);
    await screen.findByRole("textbox", { name: "My notes" });

    // Enhanced notes lazy tab still plays citations
    fireEvent.click(screen.getByRole("tab", { name: "Enhanced notes" }));
    const cite = await screen.findByRole("button", { name: "Play from 00:05" });
    fireEvent.click(cite);
    expect(usePlayerStore.getState().request).toMatchObject({
      meetingId: "m1",
      startMs: 5_000,
      seekMs: 3_000,
    });

    // Settings opens lazily, saves four new fields
    const settingsBtn = screen.getByRole("button", { name: "Settings" });
    settingsBtn.focus();
    fireEvent.click(settingsBtn);
    const keepRunning = (await screen.findByLabelText(
      "Keep running in the menu bar when the window closes",
    )) as HTMLInputElement;
    await waitFor(() => {
      expect(document.activeElement?.closest('[role="dialog"]')).not.toBeNull();
    });
    fireEvent.click(keepRunning);
    fireEvent.click(screen.getByLabelText("Suggest recording when a meeting starts"));
    fireEvent.change(screen.getByLabelText("Start or stop recording from anywhere"), {
      target: { value: "ctrl_option_cmd_r" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("save_settings", {
        settings: {
          ...BASE_SETTINGS,
          keep_running_in_tray: true,
          meeting_detection_enabled: false,
          global_hotkey: "ctrl_option_cmd_r",
        },
      });
    });

    // Delete still confirms through lazy ConfirmDialog
    fireEvent.click(screen.getByRole("button", { name: "Delete Weekly sync" }));
    const confirmBtn = await screen.findByRole("button", { name: "Delete meeting" });
    fireEvent.click(confirmBtn);
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("delete_meeting", { id: "m1" });
    });
  });

  it("Settings General disables keep-running when menu bar is off, maps Off to null, and shows save error", async () => {
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "save_settings") {
        throw { kind: "invalid_input", message: "Shortcut already in use" };
      }
      return defaultMock(cmd, args);
    });

    useAppStore.setState({
      settings: { ...BASE_SETTINGS, tray_enabled: true, global_hotkey: "ctrl_option_r" },
      settingsOpen: true,
      settingsTab: "general",
    });

    render(<SettingsDialog />);

    const trayBox = (await screen.findByLabelText("Show in the menu bar")) as HTMLInputElement;
    const keepBox = screen.getByLabelText(
      "Keep running in the menu bar when the window closes",
    ) as HTMLInputElement;
    const hotkeySelect = screen.getByLabelText(
      "Start or stop recording from anywhere",
    ) as HTMLSelectElement;

    expect(keepBox.disabled).toBe(false);
    fireEvent.click(trayBox);
    expect(keepBox.disabled).toBe(true);
    expect(screen.getByText(/Turn on Show in the menu bar to use this\./)).toBeTruthy();

    fireEvent.change(hotkeySelect, { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("save_settings", {
        settings: {
          ...BASE_SETTINGS,
          tray_enabled: false,
          keep_running_in_tray: false,
          global_hotkey: null,
        },
      });
    });

    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain("Shortcut already in use");
  });

  it("CopyMenu copies rich/markdown, exports with status or silent cancel, reports error, and closes on Escape", async () => {
    let exportResult: string | null = "/Users/me/Documents/Notes.md";
    let failCopy = false;

    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "copy_note") {
        if (failCopy) throw { kind: "storage", message: "Pasteboard unavailable" };
        return undefined;
      }
      if (cmd === "export_note") return exportResult;
      return undefined;
    });

    render(<CopyMenu meetingId="m1" source={{ kind: "enhanced" }} />);

    // Copy sends rich
    fireEvent.click(screen.getByRole("button", { name: "Copy" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("copy_note", {
        meetingId: "m1",
        source: { kind: "enhanced" },
        format: "rich",
      });
    });
    expect(screen.getByRole("button", { name: "Copied" })).toBeTruthy();
    expect(useAppStore.getState().liveAnnouncement).toBe("Copied");

    // Open More, Copy Markdown sends markdown
    const moreBtn = screen.getByRole("button", { name: "More copy options" });
    fireEvent.click(moreBtn);
    expect(moreBtn.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(screen.getByRole("button", { name: "Copy Markdown" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("copy_note", {
        meetingId: "m1",
        source: { kind: "enhanced" },
        format: "markdown",
      });
    });
    expect(moreBtn.getAttribute("aria-expanded")).toBe("false");

    // Export shows Saved <name>
    fireEvent.click(moreBtn);
    fireEvent.click(screen.getByRole("button", { name: "Export .md file…" }));
    expect((await screen.findByRole("status")).textContent).toBe("Saved Notes.md");

    // Cancelled export shows nothing
    exportResult = null;
    fireEvent.click(moreBtn);
    fireEvent.click(screen.getByRole("button", { name: "Export .md file…" }));
    await waitFor(() => {
      expect(screen.queryByRole("status")).toBeNull();
    });

    // Escape closes and returns focus to More
    fireEvent.click(moreBtn);
    const mdChoice = screen.getByRole("button", { name: "Copy Markdown" });
    mdChoice.focus();
    fireEvent.keyDown(mdChoice, { key: "Escape" });
    expect(moreBtn.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(moreBtn);

    // Failure shows alert
    failCopy = true;
    fireEvent.click(screen.getByRole("button", { name: "Copied" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Pasteboard unavailable");
  });

  it("RecipesTab uses CopyMenu for markdown runs and keeps old copy button for plain_text and json", async () => {
    const recipes: Recipe[] = [
      { id: "r-md", name: "Summary", instructions: "x", output_format: "markdown", built_in: true },
      { id: "r-txt", name: "Email", instructions: "x", output_format: "plain_text", built_in: true },
      { id: "r-json", name: "Data", instructions: "x", output_format: "json", built_in: true },
    ];
    const runs: RecipeRun[] = [
      {
        id: "run-md",
        meeting_id: "m1",
        recipe_id: "r-md",
        recipe_name: "Summary",
        output_format: "markdown",
        output: "# Hi",
        llm_provider: "anthropic",
        llm_model: "claude",
        created_at: "2026-01-05T09:00:00Z",
      },
      {
        id: "run-txt",
        meeting_id: "m1",
        recipe_id: "r-txt",
        recipe_name: "Email",
        output_format: "plain_text",
        output: "Hello",
        llm_provider: "anthropic",
        llm_model: "claude",
        created_at: "2026-01-05T09:00:00Z",
      },
      {
        id: "run-json",
        meeting_id: "m1",
        recipe_id: "r-json",
        recipe_name: "Data",
        output_format: "json",
        output: '{"a":1}',
        llm_provider: "anthropic",
        llm_model: "claude",
        created_at: "2026-01-05T09:00:00Z",
      },
    ];

    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "list_recipes") return recipes;
      if (cmd === "list_recipe_runs") return runs;
      if (cmd === "list_webhooks") return [];
      return undefined;
    });

    useAppStore.setState({ activeMeetingId: "m1", activeMeeting: makeMeeting("m1") });
    useWorkflowStore.setState({ recipes, runs, runsMeetingId: "m1" });

    render(<RecipesTab />);

    expect(screen.getByRole("button", { name: "Copy" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "More copy options" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Copy text" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Copy JSON" })).toBeTruthy();
  });

  it("detection banner loads on bootstrap, handles event/app labels, start, snooze, dismiss, mismatched clear, and recording hide", async () => {
    const detectedWithEvent: MeetingDetection = {
      id: "det-1",
      started_at: "2026-01-05T09:00:00Z",
      app_name: "Zoom",
      event: {
        id: "ev-1",
        series_id: null,
        title: "Design review",
        starts_at: "2026-01-05T09:00:00Z",
        ends_at: "2026-01-05T10:00:00Z",
        calendar_name: "Work",
        attendees: [],
        join_service: null,
      },
    };

    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "meeting_detection") return detectedWithEvent;
      if (cmd === "start_recording") return makeMeeting("m-rec", "Design review");
      if (cmd === "snooze_meeting_detection") return undefined;
      if (cmd === "dismiss_meeting_detection") return undefined;
      return defaultMock(cmd, args);
    });

    await useAppStore.getState().bootstrap();
    expect(useDetectStore.getState().detection).toEqual(detectedWithEvent);

    const { rerender } = render(<InlineStatusBar />);
    expect(screen.getByText("Meeting in progress: Design review")).toBeTruthy();

    // Start recording passes event id
    fireEvent.click(screen.getByRole("button", { name: "Start recording" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("start_recording", {
        title: null,
        eventId: "ev-1",
        space: null,
      });
    });

    // Hidden while recording
    expect(screen.queryByText("Meeting in progress: Design review")).toBeNull();

    // Stop recording and show app_name label
    act(() => {
      useRecordingStore.getState().applyRecordingState({ meeting_id: null, elapsed_ms: 0 });
      useDetectStore.getState().setDetection({
        id: "det-2",
        started_at: "2026-01-05T09:05:00Z",
        app_name: "Google Meet",
        event: null,
      });
    });
    rerender(<InlineStatusBar />);
    expect(screen.getByText("Meeting in progress in Google Meet")).toBeTruthy();

    // Mismatched clear id does nothing
    act(() => {
      useDetectStore.getState().clearDetection("other-id");
    });
    expect(useDetectStore.getState().detection?.id).toBe("det-2");

    // Snooze calls command and clears line
    fireEvent.click(screen.getByRole("button", { name: "Snooze 30 min" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("snooze_meeting_detection", { id: "det-2" });
      expect(useDetectStore.getState().detection).toBeNull();
    });

    // Dismiss calls command and clears line
    act(() => {
      useDetectStore.getState().setDetection({
        id: "det-3",
        started_at: "2026-01-05T09:10:00Z",
        app_name: "Slack",
        event: null,
      });
    });
    fireEvent.click(await screen.findByRole("button", { name: "Dismiss" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("dismiss_meeting_detection", { id: "det-3" });
      expect(useDetectStore.getState().detection).toBeNull();
    });
  });

  it("outside edits: silent reload when clean, conflict banner pauses autosave/flush, Reload/Keep mine, missing, title change, and savedRawNotes base tracking", async () => {
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "get_meeting") {
        return makeDetail("m1", "from disk", "enh", "Renamed outside");
      }
      if (cmd === "save_raw_notes") return undefined;
      return defaultMock(cmd, args);
    });

    useAppStore.setState({
      meetings: [makeMeeting("m1")],
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      rawNotes: "clean notes",
      savedRawNotes: "clean notes",
      activeTab: "enhanced",
      isDirty: false,
    });

    // Silent reload when clean keeps active tab
    await useAppStore.getState().handleVaultMeetingUpdated({
      meeting_id: "m1",
      change: "modified",
      title_changed: true,
      raw_changed: true,
      enhanced_changed: false,
      meeting: makeMeeting("m1", "Renamed outside"),
    });
    expect(useAppStore.getState().rawNotes).toBe("from disk");
    expect(useAppStore.getState().savedRawNotes).toBe("from disk");
    expect(useAppStore.getState().activeTab).toBe("enhanced");
    expect(useAppStore.getState().activeMeeting?.title).toBe("Renamed outside");
    expect(useAppStore.getState().meetings[0]?.title).toBe("Renamed outside");
    expect(useAppStore.getState().externalConflict).toBe(false);

    // Dirty + raw_changed opens banner; autosave waits; flush returns false; switch refused
    vi.useFakeTimers();
    function AutosaveHarness() {
      useAutosave();
      return null;
    }
    useAppStore.setState({ rawNotes: "my unsaved edit", isDirty: true, notesVersion: 2 });
    render(<AutosaveHarness />);
    render(<InlineStatusBar />);

    await act(async () => {
      await useAppStore.getState().handleVaultMeetingUpdated({
        meeting_id: "m1",
        change: "modified",
        title_changed: false,
        raw_changed: true,
        enhanced_changed: false,
        meeting: makeMeeting("m1", "Renamed outside"),
      });
    });

    expect(useAppStore.getState().externalConflict).toBe(true);
    expect(screen.getByText("This meeting's notes were changed in another app.")).toBeTruthy();

    invokeMock.mockClear();
    await act(async () => {
      vi.advanceTimersByTime(AUTOSAVE_DELAY_MS + 100);
    });
    expect(invokeMock).not.toHaveBeenCalledWith("save_raw_notes", expect.anything());
    expect(await useAppStore.getState().flushRawNotes()).toBe(false);
    expect(invokeMock).not.toHaveBeenCalledWith("save_raw_notes", expect.anything());

    vi.useRealTimers();
    await useAppStore.getState().selectMeeting("m2");
    expect(useAppStore.getState().activeMeetingId).toBe("m1");
    expect(useAppStore.getState().noticeError).toBe("Choose Reload or Keep mine first.");

    // Keep mine saves with baseRawNotes: null
    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("save_raw_notes", {
        id: "m1",
        rawNotes: "my unsaved edit",
        anchors: [],
        baseRawNotes: null,
      });
      expect(useAppStore.getState().externalConflict).toBe(false);
      expect(useAppStore.getState().savedRawNotes).toBe("my unsaved edit");
    });

    // Conflict rejection opens banner
    invokeMock.mockImplementationOnce(async () => {
      throw { kind: "conflict", message: "Changed on disk" };
    });
    useAppStore.setState({ rawNotes: "another edit", isDirty: true, notesVersion: 3 });
    expect(await useAppStore.getState().flushRawNotes()).toBe(false);
    expect(useAppStore.getState().externalConflict).toBe(true);

    // Reload replaces text
    invokeMock.mockImplementationOnce(async () => makeDetail("m1", "reloaded text"));
    fireEvent.click(await screen.findByRole("button", { name: "Reload" }));
    await waitFor(() => {
      expect(useAppStore.getState().rawNotes).toBe("reloaded text");
      expect(useAppStore.getState().savedRawNotes).toBe("reloaded text");
      expect(useAppStore.getState().externalConflict).toBe(false);
      expect(useAppStore.getState().isDirty).toBe(false);
    });

    // Missing shows its notice
    await useAppStore.getState().handleVaultMeetingUpdated({
      meeting_id: "m1",
      change: "missing",
      title_changed: false,
      raw_changed: false,
      enhanced_changed: false,
      meeting: makeMeeting("m1"),
    });
    expect(useAppStore.getState().noticeError).toBe(
      "This meeting's file was moved or deleted outside the app.",
    );
  });

  it("savedRawNotes advances to the text sent, not newer text typed while saving, and stale re-reads are dropped", async () => {
    let resolveSave: (() => void) | null = null;
    let resolveRead: ((value: MeetingDetail) => void) | null = null;

    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "save_raw_notes") {
        return new Promise<void>((resolve) => {
          resolveSave = resolve;
        });
      }
      if (cmd === "get_meeting") {
        return new Promise<MeetingDetail>((resolve) => {
          resolveRead = resolve;
        });
      }
      return Promise.resolve(undefined);
    });

    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      rawNotes: "sent text",
      savedRawNotes: "initial",
      isDirty: true,
      notesVersion: 1,
    });

    const savePromise = useAppStore.getState().flushRawNotes();
    // User keeps typing while the save is in flight.
    await waitFor(() => {
      expect(resolveSave).not.toBeNull();
    });
    useAppStore.getState().updateRawNotes("newer text", []);

    resolveSave!();
    await savePromise;

    expect(useAppStore.getState().savedRawNotes).toBe("sent text");
    expect(useAppStore.getState().rawNotes).toBe("newer text");
    expect(useAppStore.getState().isDirty).toBe(true);

    // Stale vault re-read returning after switching to m2 is dropped.
    useAppStore.setState({ isDirty: false });
    const rereadPromise = useAppStore.getState().handleVaultMeetingUpdated({
      meeting_id: "m1",
      change: "modified",
      title_changed: false,
      raw_changed: true,
      enhanced_changed: false,
      meeting: makeMeeting("m1"),
    });
    useAppStore.setState({
      activeMeetingId: "m2",
      activeMeeting: makeMeeting("m2", "Second"),
      rawNotes: "m2 notes",
      savedRawNotes: "m2 notes",
    });
    resolveRead!(makeDetail("m1", "stale m1 notes"));
    await rereadPromise;

    expect(useAppStore.getState().rawNotes).toBe("m2 notes");
    expect(useAppStore.getState().savedRawNotes).toBe("m2 notes");
  });

  it("outside recording saves open meeting notes first and microphone_denied opens PermissionDialog", async () => {
    const order: string[] = [];
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      order.push(`${cmd}:${args?.id ?? ""}`);
      if (cmd === "save_raw_notes") return undefined;
      if (cmd === "get_meeting") return makeDetail("m-new", "");
      return defaultMock(cmd, args);
    });

    render(<AppShell />);
    await waitFor(() => {
      expect(listeners.has("recording-changed-outside")).toBe(true);
    });

    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      rawNotes: "unsaved before hotkey",
      savedRawNotes: "old",
      isDirty: true,
      notesVersion: 1,
    });
    order.length = 0;

    await act(async () => {
      emitEvent("recording-changed-outside", {
        meeting: makeMeeting("m-new", "Outside meeting"),
        recording: true,
        error: null,
      });
    });

    await waitFor(() => {
      expect(useAppStore.getState().activeMeetingId).toBe("m-new");
    });
    expect(order.indexOf("save_raw_notes:m1")).toBeGreaterThanOrEqual(0);
    expect(order.indexOf("save_raw_notes:m1")).toBeLessThan(order.indexOf("get_meeting:m-new"));
    expect(invokeMock).toHaveBeenCalledWith("save_raw_notes", {
      id: "m1",
      rawNotes: "unsaved before hotkey",
      anchors: [],
      baseRawNotes: "old",
    });

    await act(async () => {
      emitEvent("recording-changed-outside", {
        meeting: null,
        recording: false,
        error: { kind: "microphone_denied", message: "Mic is off" },
      });
    });

    expect(await screen.findByRole("dialog")).toBeTruthy();
    expect(screen.getByText("Mic is off")).toBeTruthy();
  });

  function openWithUnsaved(rawNotes: string): void {
    useAppStore.setState({
      meetings: [makeMeeting("m1"), makeMeeting("m2", "Second")],
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      rawNotes,
      savedRawNotes: "saved",
      isDirty: true,
      notesVersion: 1,
    });
  }

  it("a save refused while switching meetings keeps the meeting and its text open", async () => {
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "save_raw_notes") throw { kind: "conflict", message: "Changed on disk" };
      return defaultMock(cmd, args);
    });
    openWithUnsaved("typed here");

    await useAppStore.getState().selectMeeting("m2");
    expect(useAppStore.getState().activeMeetingId).toBe("m1");
    expect(useAppStore.getState().rawNotes).toBe("typed here");
    expect(useAppStore.getState().isDirty).toBe(true);
    expect(useAppStore.getState().externalConflict).toBe(true);
    expect(useAppStore.getState().noticeError).toBe("Choose Reload or Keep mine first.");
    expect(invokeMock).not.toHaveBeenCalledWith("get_meeting", expect.anything());

    await useAppStore.getState().startRecording();
    expect(invokeMock).not.toHaveBeenCalledWith("start_recording", expect.anything());
    expect(useAppStore.getState().isRecordingActionPending).toBe(false);
  });

  it("a save that fails for another reason asks before the text is given up", async () => {
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "save_raw_notes") throw { kind: "not_found", message: "The file is gone." };
      if (cmd === "get_meeting") return makeDetail("m2", "second notes");
      return defaultMock(cmd, args);
    });
    openWithUnsaved("typed here");

    await useAppStore.getState().selectMeeting("m2");
    expect(useAppStore.getState().activeMeetingId).toBe("m1");
    expect(useAppStore.getState().rawNotes).toBe("typed here");
    const dialog = useAppStore.getState().confirmDialog;
    expect(dialog?.title).toBe("Leave without saving?");
    expect(dialog?.body).toContain("The file is gone.");

    await dialog!.onConfirm();
    await waitFor(() => {
      expect(useAppStore.getState().rawNotes).toBe("second notes");
    });
    expect(useAppStore.getState().activeMeetingId).toBe("m2");
  });

  it("text typed while a recording starts is saved to the meeting it was typed in", async () => {
    let started: ((meeting: Meeting) => void) | null = null;
    const saves: unknown[] = [];
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "save_raw_notes") {
        saves.push([args?.id, args?.rawNotes, args?.baseRawNotes]);
        return undefined;
      }
      if (cmd === "get_meeting" && args?.id !== "m1") return makeDetail(String(args?.id), "");
      if (cmd === "start_recording") {
        return new Promise<Meeting>((resolve) => {
          started = resolve;
        });
      }
      return defaultMock(cmd, args);
    });
    openWithUnsaved("before");

    const start = useAppStore.getState().startRecording();
    await waitFor(() => {
      expect(started).not.toBeNull();
    });
    useAppStore.getState().updateRawNotes("before and after", []);
    started!(makeMeeting("m-rec", "New"));
    await start;

    expect(saves).toEqual([
      ["m1", "before", "saved"],
      ["m1", "before and after", "before"],
    ]);
    expect(useAppStore.getState().activeMeetingId).toBe("m-rec");
    expect(useAppStore.getState().rawNotes).toBe("");
  });

  it("a recording started outside never takes the place of notes in conflict, or empties itself", async () => {
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) =>
      defaultMock(cmd, args),
    );
    openWithUnsaved("typed here");
    useAppStore.setState({ externalConflict: true });
    const outside = { meeting: makeMeeting("m-rec", "New"), recording: true, error: null };

    await useAppStore.getState().handleOutsideRecording(outside);
    expect(useAppStore.getState().activeMeetingId).toBe("m1");
    expect(useAppStore.getState().rawNotes).toBe("typed here");
    expect(useAppStore.getState().meetings.map((m) => m.id)).toContain("m-rec");

    useAppStore.setState({
      activeMeetingId: "m-rec",
      activeMeeting: makeMeeting("m-rec", "New"),
      rawNotes: "already open",
      savedRawNotes: "already open",
      externalConflict: false,
      isDirty: false,
    });
    await useAppStore.getState().handleOutsideRecording(outside);
    expect(useAppStore.getState().rawNotes).toBe("already open");
  });

  it("two outside changes close together both reach the screen", async () => {
    const reads: Array<(detail: MeetingDetail) => void> = [];
    invokeMock.mockImplementation((cmd: string) =>
      cmd === "get_meeting"
        ? new Promise<MeetingDetail>((resolve) => reads.push(resolve))
        : Promise.resolve(undefined),
    );
    openWithUnsaved("saved");
    useAppStore.setState({ isDirty: false });
    const update = (raw: boolean) =>
      useAppStore.getState().handleVaultMeetingUpdated({
        meeting_id: "m1",
        change: "modified",
        title_changed: false,
        raw_changed: raw,
        enhanced_changed: !raw,
        meeting: makeMeeting("m1"),
      });

    const both = [update(true), update(false)];
    reads[1]!(makeDetail("m1", "new raw", "new enhanced"));
    reads[0]!(makeDetail("m1", "new raw", "old enhanced"));
    await Promise.all(both);
    expect(useAppStore.getState().rawNotes).toBe("new raw");
    expect(useAppStore.getState().savedRawNotes).toBe("new raw");
    expect(useAppStore.getState().enhancedNotes).toBe("new enhanced");
  });

  it("Reload waits for a save already on its way", async () => {
    const order: string[] = [];
    let landed: (() => void) | null = null;
    invokeMock.mockImplementation((cmd: string) => {
      order.push(cmd);
      if (cmd === "save_raw_notes") {
        return new Promise<void>((resolve) => {
          landed = resolve;
        });
      }
      return Promise.resolve(makeDetail("m1", "from disk"));
    });
    openWithUnsaved("on its way");
    const save = useAppStore.getState().flushRawNotes();
    await waitFor(() => {
      expect(landed).not.toBeNull();
    });
    useAppStore.setState({ externalConflict: true });

    const reload = useAppStore.getState().reloadActiveMeetingFromDisk();
    await Promise.resolve();
    expect(order).toEqual(["save_raw_notes"]);
    landed!();
    await Promise.all([save, reload]);
    expect(order).toEqual(["save_raw_notes", "get_meeting"]);
    expect(useAppStore.getState().rawNotes).toBe("from disk");
    expect(useAppStore.getState().savedRawNotes).toBe("from disk");
    expect(useAppStore.getState().isDirty).toBe(false);
  });

  it("undo after an outside edit does not bring back the text it replaced", async () => {
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) =>
      cmd === "get_meeting" ? makeDetail("m1", "one two from disk") : defaultMock(cmd, args),
    );
    openWithUnsaved("one");
    render(<NotesEditor />);
    const editor = screen.getByRole<HTMLTextAreaElement>("textbox", { name: "My notes" });
    editor.focus();
    fireEvent.change(editor, { target: { value: "one two" } });
    editor.setSelectionRange(3, 3);
    fireEvent.select(editor);
    useAppStore.setState({ isDirty: false, savedRawNotes: "one two" });

    await act(async () => {
      await useAppStore.getState().handleVaultMeetingUpdated({
        meeting_id: "m1",
        change: "modified",
        title_changed: false,
        raw_changed: true,
        enhanced_changed: false,
        meeting: makeMeeting("m1"),
      });
    });
    expect(editor.value).toBe("one two from disk");
    expect(editor.selectionStart).toBe(3);

    fireEvent.keyDown(editor, { key: "z", metaKey: true });
    expect(useAppStore.getState().rawNotes).toBe("one two from disk");
  });

  it("a detection that arrives while the first read runs is kept", async () => {
    let answer: ((detection: MeetingDetection | null) => void) | null = null;
    invokeMock.mockImplementation(
      () =>
        new Promise<MeetingDetection | null>((resolve) => {
          answer = resolve;
        }),
    );
    const load = useDetectStore.getState().loadDetection();
    const newer = { id: "d2", started_at: "2026-01-05T09:00:00Z", app_name: "Zoom", event: null };
    useDetectStore.getState().setDetection(newer);
    answer!(null);
    await load;
    expect(useDetectStore.getState().detection).toEqual(newer);
  });

  it("CopyMenu gives focus back to More after a choice", async () => {
    invokeMock.mockResolvedValue(null);
    render(<CopyMenu meetingId="m1" source={{ kind: "enhanced" }} />);
    const more = screen.getByRole("button", { name: "More copy options" });
    fireEvent.click(more);
    const choice = screen.getByRole("button", { name: "Export .md file…" });
    choice.focus();
    fireEvent.click(choice);
    await waitFor(() => {
      expect(document.activeElement).toBe(more);
    });
  });
});
