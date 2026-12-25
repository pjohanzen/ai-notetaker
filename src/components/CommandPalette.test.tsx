import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
const writeText = vi.fn();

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
    onCloseRequested: () => Promise.resolve(() => {}),
    close: () => Promise.resolve(),
    destroy: () => Promise.resolve(),
  }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(() => Promise.resolve(null)),
}));

import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore } from "../stores/appStore";
import { usePlayerStore } from "../stores/playerStore";
import { useRecordingStore } from "../stores/recordingStore";
import { useSpacesStore } from "../stores/spacesStore";
import type { SearchHit } from "../types/ipc";
import { AppShell } from "./AppShell";
import { CommandPalette } from "./CommandPalette";
import { BASE_SETTINGS, backend, makeDetail, makeMeeting, makeSpace } from "./testSupport";

function hit(overrides: Partial<SearchHit> = {}): SearchHit {
  return {
    meeting_id: "m2",
    meeting_title: "Budget review",
    created_at: "2026-01-05T09:00:00Z",
    source: "notes",
    snippet: "We discussed the budget",
    start_ms: 15_000,
    ...overrides,
  };
}

function installClipboard() {
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText },
    configurable: true,
  });
}

function PaletteHarness() {
  const open = useAppStore((s) => s.commandPaletteOpen);
  return (
    <div>
      <button
        type="button"
        onClick={() => useAppStore.getState().setCommandPaletteOpen(true)}
      >
        Open palette
      </button>
      {open ? <CommandPalette /> : null}
    </div>
  );
}

beforeEach(() => {
  invokeMock.mockReset();
  writeText.mockReset();
  writeText.mockResolvedValue(undefined);
  installClipboard();
  useAppStore.getState().resetForTests();
  usePlayerStore.getState().clearRequest();
  useAppStore.setState({
    settings: BASE_SETTINGS,
    bootstrapped: true,
  });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("CommandPalette", () => {
  it("Cmd+K opens and closes the lazy palette, and Escape closes it", async () => {
    invokeMock.mockImplementation(
      backend({
        get_meeting: () => makeDetail(makeMeeting("m1")),
      }),
    );
    useAppStore.setState({ commandPaletteOpen: false });

    render(<AppShell />);

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    expect(useAppStore.getState().commandPaletteOpen).toBe(true);
    const dialog = await screen.findByRole("dialog", { name: "Command palette" });
    const combobox = screen.getByRole("combobox");
    expect(document.activeElement).toBe(combobox);
    expect(combobox.getAttribute("aria-expanded")).toBe("true");
    expect(combobox.getAttribute("aria-controls")).toBe("command-palette-list");
    expect(dialog.contains(combobox)).toBe(true);

    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => {
      expect(useAppStore.getState().commandPaletteOpen).toBe(false);
    });
    await waitFor(() => {
      expect(screen.queryByRole("dialog", { name: "Command palette" })).toBeNull();
    });

    // Toggled again with Cmd+K, then Ctrl+K also toggles the same way.
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    expect(useAppStore.getState().commandPaletteOpen).toBe(true);
    await screen.findByRole("dialog", { name: "Command palette" });
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    expect(useAppStore.getState().commandPaletteOpen).toBe(false);
    await waitFor(() => {
      expect(screen.queryByRole("dialog", { name: "Command palette" })).toBeNull();
    });
  });

  it("ignores Cmd+K with Alt held and does not open while closed otherwise", async () => {
    invokeMock.mockImplementation(backend());
    render(<AppShell />);
    fireEvent.keyDown(window, { key: "k", metaKey: true, altKey: true });
    expect(useAppStore.getState().commandPaletteOpen).toBe(false);
  });

  it("navigates with ArrowDown, ArrowUp, Home, End, and executes with Enter", async () => {
    invokeMock.mockImplementation(
      backend({
        start_recording: () => makeMeeting("rec"),
        get_meeting: () => makeDetail(makeMeeting("rec")),
      }),
    );
    useAppStore.setState({ commandPaletteOpen: true });

    render(<CommandPalette />);
    const combobox = screen.getByRole("combobox");

    const first = screen.getByRole("option", { name: "Start Meeting" });
    expect(first.getAttribute("aria-selected")).toBe("true");
    expect(combobox.getAttribute("aria-activedescendant")).toBe("palette-option-start-meeting");

    fireEvent.keyDown(combobox, { key: "ArrowDown" });
    expect(screen.getByRole("option", { name: "Quick Voice Memo" }).getAttribute("aria-selected")).toBe(
      "true",
    );

    fireEvent.keyDown(combobox, { key: "ArrowUp" });
    expect(screen.getByRole("option", { name: "Start Meeting" }).getAttribute("aria-selected")).toBe(
      "true",
    );

    // ArrowUp from the first item wraps to the last option.
    fireEvent.keyDown(combobox, { key: "ArrowUp" });
    const last = screen.getByRole("option", { name: "Vault root" });
    expect(last.getAttribute("aria-selected")).toBe("true");
    expect(combobox.getAttribute("aria-activedescendant")).toBe(
      "palette-option-space-vault-root",
    );

    fireEvent.keyDown(combobox, { key: "Home" });
    expect(screen.getByRole("option", { name: "Start Meeting" }).getAttribute("aria-selected")).toBe(
      "true",
    );

    fireEvent.keyDown(combobox, { key: "End" });
    expect(screen.getByRole("option", { name: "Vault root" }).getAttribute("aria-selected")).toBe(
      "true",
    );

    // End then ArrowDown wraps back to the first option.
    fireEvent.keyDown(combobox, { key: "ArrowDown" });
    expect(screen.getByRole("option", { name: "Start Meeting" }).getAttribute("aria-selected")).toBe(
      "true",
    );

    fireEvent.keyDown(combobox, { key: "Enter" });
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("start_recording", {
        title: null,
        eventId: null,
        space: null,
      });
    });
    expect(useAppStore.getState().commandPaletteOpen).toBe(false);
    expect(useRecordingStore.getState().meetingId).toBe("rec");
  });

  it("triggers Start Voice Memo, Ask Memory, Open Commitments Hub, and Open Settings", async () => {
    invokeMock.mockImplementation(
      backend({
        start_voice_memo: () => makeMeeting("vm1", { title: "Quick memo", kind: "voice_memo" }),
        get_meeting: () => makeDetail(makeMeeting("vm1", { title: "Quick memo", kind: "voice_memo" })),
      }),
    );
    useAppStore.setState({ commandPaletteOpen: true });
    const { unmount } = render(<CommandPalette />);

    fireEvent.click(screen.getByRole("option", { name: "Quick Voice Memo" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("start_voice_memo", { space: null });
    });
    expect(useRecordingStore.getState().meetingId).toBe("vm1");
    expect(useAppStore.getState().activeMeeting?.kind).toBe("voice_memo");
    expect(useAppStore.getState().activeView).toBe("meeting");
    unmount();

    // Ask Memory switches the right rail to Memory.
    useAppStore.setState({ commandPaletteOpen: true, activeRail: "transcript" });
    const askRender = render(<CommandPalette />);
    fireEvent.click(screen.getByRole("option", { name: "Ask Memory" }));
    expect(useAppStore.getState().activeRail).toBe("memory");
    askRender.unmount();

    // Open Commitments Hub switches the workspace view.
    useAppStore.setState({ commandPaletteOpen: true, activeView: "meeting" });
    const hubRender = render(<CommandPalette />);
    fireEvent.click(screen.getByRole("option", { name: "Open Commitments Hub" }));
    await waitFor(() => {
      expect(useAppStore.getState().activeView).toBe("commitments_hub");
    });
    hubRender.unmount();

    // Open Settings opens the General tab.
    useAppStore.setState({ commandPaletteOpen: true, settingsOpen: false });
    render(<CommandPalette />);
    fireEvent.click(screen.getByRole("option", { name: "Open Settings" }));
    expect(useAppStore.getState().settingsOpen).toBe(true);
    expect(useAppStore.getState().settingsTab).toBe("general");
  });

  it("copies the disclosure notice and exports redacted diagnostics", async () => {
    invokeMock.mockImplementation(
      backend({
        export_redacted_diagnostics: () => "diagnostics-2026-12-25.txt",
      }),
    );
    useAppStore.setState({ commandPaletteOpen: true });
    const { unmount } = render(<CommandPalette />);

    fireEvent.click(screen.getByRole("option", { name: "Copy Disclosure Notice" }));
    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith(BASE_SETTINGS.disclosure_notice);
    });
    expect(useAppStore.getState().liveAnnouncement).toBe("Copied");
    unmount();

    useAppStore.setState({ commandPaletteOpen: true, liveAnnouncement: "" });
    render(<CommandPalette />);
    fireEvent.click(screen.getByRole("option", { name: "Export Redacted Diagnostics" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("export_redacted_diagnostics");
    });
    await waitFor(() => {
      expect(useAppStore.getState().liveAnnouncement).toBe("Saved diagnostics-2026-12-25.txt");
    });
  });

  it("filters spaces and moves the current meeting", async () => {
    useSpacesStore.setState({ spaces: [makeSpace("Clients", 2)], filter: null });
    useAppStore.setState({
      commandPaletteOpen: true,
      activeMeeting: makeMeeting("m1", { title: "Weekly sync" }),
      activeMeetingId: "m1",
    });
    const { unmount } = render(<CommandPalette />);

    fireEvent.click(screen.getByRole("option", { name: "Clients" }));
    expect(useSpacesStore.getState().filter).toBe("Clients");
    unmount();

    useSpacesStore.setState({ filter: null });
    useAppStore.setState({ commandPaletteOpen: true });
    const rootRender = render(<CommandPalette />);
    fireEvent.click(screen.getByRole("option", { name: "Vault root" }));
    expect(useSpacesStore.getState().filter).toBe("");
    rootRender.unmount();

    useSpacesStore.setState({ filter: "Clients" });
    useAppStore.setState({ commandPaletteOpen: true, moveMeetingId: null });
    render(<CommandPalette />);
    fireEvent.click(screen.getByRole("option", { name: /Move current meeting/ }));
    expect(useAppStore.getState().moveMeetingId).toBe("m1");
    expect(useSpacesStore.getState().filter).toBe("Clients");
  });

  it("shows recent meetings when empty and searches FTS5 with a debounce and stale guard", async () => {
    let resolveFirst: ((value: SearchHit[]) => void) | null = null;
    invokeMock.mockImplementation((cmd: string, args?: { query?: string; limit?: number }) => {
      if (cmd === "search_meetings") {
        if (args?.query === "first") {
          return new Promise<SearchHit[]>((resolve) => {
            resolveFirst = resolve;
          });
        }
        if (args?.query === "second") {
          return Promise.resolve([hit({ meeting_id: "m9", meeting_title: "Latest hit", start_ms: 15_000 })]);
        }
        return Promise.resolve([]);
      }
      if (cmd === "get_meeting") {
        return Promise.resolve(makeDetail(makeMeeting("m9", { title: "Latest hit" })));
      }
      return Promise.resolve(undefined);
    });
    useAppStore.setState({
      commandPaletteOpen: true,
      meetings: Array.from({ length: 10 }, (_, i) =>
        makeMeeting(`m${i}`, { title: `Recent ${i}` }),
      ),
    });
    render(<CommandPalette />);

    // Empty query: up to 8 recent meetings are offered.
    expect(screen.getByRole("option", { name: "Recent 0" })).toBeTruthy();
    expect(screen.getByRole("option", { name: "Recent 7" })).toBeTruthy();
    expect(screen.queryByRole("option", { name: "Recent 8" })).toBeNull();
    expect(invokeMock).not.toHaveBeenCalledWith("search_meetings", expect.anything());

    const combobox = screen.getByRole("combobox");
    fireEvent.change(combobox, { target: { value: "first" } });
    // Typing is debounced.
    expect(invokeMock).not.toHaveBeenCalledWith("search_meetings", expect.anything());
    await waitFor(() => {
      expect(resolveFirst).not.toBeNull();
    });
    expect(invokeMock).toHaveBeenCalledWith("search_meetings", { query: "first", limit: 15 });

    fireEvent.change(combobox, { target: { value: "second" } });
    await waitFor(() => {
      expect(screen.getByRole("option", { name: "Latest hit" })).toBeTruthy();
    });
    expect(screen.getByText("00:15 · We discussed the budget")).toBeTruthy();

    // The first response arrives late and must be ignored.
    await act(async () => {
      resolveFirst!([
        hit({ meeting_id: "m1", meeting_title: "Stale hit", start_ms: 5_000 }),
      ]);
      await Promise.resolve();
    });
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(screen.queryByRole("option", { name: "Stale hit" })).toBeNull();
    expect(screen.getByRole("option", { name: "Latest hit" })).toBeTruthy();

    // Clicking a hit opens the meeting at its timestamp.
    fireEvent.click(screen.getByRole("option", { name: "Latest hit" }));
    await waitFor(() => {
      expect(useAppStore.getState().activeMeetingId).toBe("m9");
    });
    expect(usePlayerStore.getState().request).toMatchObject({
      meetingId: "m9",
      startMs: 15_000,
    });
  });

  it("offers jumping to Recipes only while a meeting is open", async () => {
    useAppStore.setState({ commandPaletteOpen: true, activeMeeting: null, activeMeetingId: null });
    const closed = render(<CommandPalette />);
    expect(screen.queryByRole("option", { name: "Recipes" })).toBeNull();
    closed.unmount();

    useAppStore.setState({
      commandPaletteOpen: true,
      activeMeeting: makeMeeting("m1", { title: "Weekly sync" }),
      activeMeetingId: "m1",
      activeTab: "notes",
      activeView: "commitments_hub",
    });
    render(<CommandPalette />);
    fireEvent.click(screen.getByRole("option", { name: "Recipes" }));
    expect(useAppStore.getState().activeTab).toBe("recipes");
    expect(useAppStore.getState().activeView).toBe("meeting");
  });

  it("exposes the sidebar ⌘K trigger, Commitments nav, Quick voice memo, and Memo badge", async () => {
    const memo = makeMeeting("vm1", { title: "Standup", kind: "voice_memo" });
    invokeMock.mockImplementation(
      backend({
        list_meetings: () => [memo],
        list_commitments_hub: () => ({
          items: [],
          total: 0,
          open_count: 0,
          done_count: 0,
          owners: [],
        }),
      }),
    );
    useAppStore.setState({
      bootstrapped: true,
      settings: BASE_SETTINGS,
      activeView: "commitments_hub",
    });

    render(<AppShell />);

    // Hub is its own lazy view in <main>.
    expect(await screen.findByRole("heading", { name: "Commitments" })).toBeTruthy();
    const nav = screen.getByRole("button", { name: "Commitments" });
    expect(nav.getAttribute("aria-current")).toBe("page");

    expect(await screen.findByText("Memo")).toBeTruthy();
    const memoButton = screen.getByRole("button", { name: "Quick voice memo" }) as HTMLButtonElement;
    expect(memoButton.disabled).toBe(false);

    // While recording, a second voice memo cannot start.
    act(() => {
      useRecordingStore.getState().applyRecordingState({ meeting_id: "vm1", elapsed_ms: 1200 });
    });
    expect(memoButton.disabled).toBe(true);
    act(() => {
      useRecordingStore.getState().reset();
    });

    const paletteTrigger = screen.getByRole("button", { name: "Open command palette" });
    expect(paletteTrigger.getAttribute("title")).toBe("Command palette (⌘K)");
    fireEvent.click(paletteTrigger);
    expect(await screen.findByRole("dialog", { name: "Command palette" })).toBeTruthy();
  });

  it("closes on backdrop click and restores focus to the trigger", async () => {
    useAppStore.setState({ commandPaletteOpen: false });
    render(<PaletteHarness />);
    const trigger = screen.getByRole("button", { name: "Open palette" });
    trigger.focus();
    fireEvent.click(trigger);

    const dialog = screen.getByRole("dialog", { name: "Command palette" });
    expect(document.activeElement).toBe(screen.getByRole("combobox"));

    fireEvent.mouseDown(dialog.parentElement!);
    await waitFor(() => {
      expect(useAppStore.getState().commandPaletteOpen).toBe(false);
    });
    expect(screen.queryByRole("dialog", { name: "Command palette" })).toBeNull();
    expect(document.activeElement).toBe(trigger);

    // Escape also restores focus.
    fireEvent.click(trigger);
    expect(await screen.findByRole("dialog", { name: "Command palette" })).toBeTruthy();
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => {
      expect(screen.queryByRole("dialog", { name: "Command palette" })).toBeNull();
    });
    expect(document.activeElement).toBe(trigger);
  });
});

describe("Phase 6 app store wiring", () => {
  it("startVoiceMemo starts a mic-only memo in the chosen Space and flushes notes first", async () => {
    const order: string[] = [];
    const memo = makeMeeting("vm1", { title: "Quick memo", kind: "voice_memo", space: "Clients" });
    invokeMock.mockImplementation(async (cmd: string, args?: { id?: string; space?: string | null }) => {
      if (cmd === "save_raw_notes" || cmd === "start_voice_memo" || cmd === "get_meeting") {
        order.push(`${cmd}:${args?.id ?? args?.space ?? ""}`);
      }
      if (cmd === "save_raw_notes") return undefined;
      if (cmd === "start_voice_memo") return memo;
      if (cmd === "get_meeting") return makeDetail(memo);
      return undefined;
    });
    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      rawNotes: "- unsaved draft",
      anchors: [],
      isDirty: true,
      notesVersion: 1,
    });

    await useAppStore.getState().startVoiceMemo("Clients");

    expect(order).toEqual([
      "save_raw_notes:m1",
      "start_voice_memo:Clients",
      "get_meeting:vm1",
    ]);
    expect(invokeMock).toHaveBeenCalledWith("start_voice_memo", { space: "Clients" });
    expect(useAppStore.getState().activeMeetingId).toBe("vm1");
    expect(useAppStore.getState().activeView).toBe("meeting");
    expect(useAppStore.getState().permissionDialog).toBeNull();
    expect(useRecordingStore.getState().meetingId).toBe("vm1");
  });

  it("startVoiceMemo asks only for Microphone when the microphone is denied", async () => {
    invokeMock.mockImplementation(
      backend({
        start_voice_memo: () => {
          throw { kind: "microphone_denied", message: "Microphone is off" };
        },
      }),
    );

    await useAppStore.getState().startVoiceMemo(null);

    expect(useRecordingStore.getState().meetingId).toBeNull();
    expect(useAppStore.getState().isRecordingActionPending).toBe(false);
    expect(useAppStore.getState().permissionDialog).toEqual({
      missing: ["microphone"],
      message: "Microphone is off",
    });
  });

  it("setActiveView flushes notes into the hub and keeps them when saving fails", async () => {
    invokeMock.mockImplementation(
      backend({
        save_raw_notes: () => undefined,
      }),
    );
    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      rawNotes: "- draft",
      anchors: [],
      isDirty: true,
      notesVersion: 1,
      activeView: "meeting",
    });

    await useAppStore.getState().setActiveView("commitments_hub");
    expect(invokeMock).toHaveBeenCalledWith("save_raw_notes", {
      id: "m1",
      rawNotes: "- draft",
      anchors: [],
      baseRawNotes: "",
    });
    expect(useAppStore.getState().activeView).toBe("commitments_hub");
    expect(useAppStore.getState().isDirty).toBe(false);
    expect(useAppStore.getState().activeMeetingId).toBe("m1");

    // A failed save never drops the text or blocks the hub.
    invokeMock.mockReset();
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "save_raw_notes") throw { kind: "storage", message: "Disk full" };
      return undefined;
    });
    useAppStore.setState({
      rawNotes: "- kept draft",
      isDirty: true,
      notesVersion: 2,
      saveStatus: "idle",
      saveError: null,
      activeView: "meeting",
    });
    await useAppStore.getState().setActiveView("commitments_hub");
    expect(useAppStore.getState().activeView).toBe("commitments_hub");
    expect(useAppStore.getState().isDirty).toBe(true);
    expect(useAppStore.getState().rawNotes).toBe("- kept draft");
    expect(useAppStore.getState().activeMeetingId).toBe("m1");
    expect(useAppStore.getState().saveError).toContain("Disk full");
  });

  it("openCommitmentSource applies the replay lead-in only with audio, and views switch back", async () => {
    const original = useAppStore.getState().selectMeeting;
    const selectSpy = vi.fn(async () => {});
    useAppStore.setState({ selectMeeting: selectSpy });
    try {
      useAppStore.setState({ activeView: "commitments_hub" });
      await useAppStore.getState().openCommitmentSource("m1", 15_000, true);
      expect(useAppStore.getState().activeView).toBe("meeting");
      expect(selectSpy).toHaveBeenLastCalledWith("m1", 13_000);

      await useAppStore.getState().openCommitmentSource("m1", 15_000, false);
      expect(selectSpy).toHaveBeenLastCalledWith("m1", null);

      await useAppStore.getState().openCommitmentSource("m1", null, true);
      expect(selectSpy).toHaveBeenLastCalledWith("m1", null);

      await useAppStore.getState().openCommitmentSource("m1", 500, true);
      expect(selectSpy).toHaveBeenLastCalledWith("m1", 0);
    } finally {
      useAppStore.setState({ selectMeeting: original });
    }

    // Selecting an open meeting and choosing an upcoming event both return to the meeting view.
    useAppStore.setState({
      activeView: "commitments_hub",
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
    });
    await useAppStore.getState().selectMeeting("m1");
    expect(useAppStore.getState().activeView).toBe("meeting");

    useAppStore.setState({ activeView: "commitments_hub" });
    act(() => {
      useAgendaStore.setState({ selectedEventId: "ev-1" });
    });
    expect(useAppStore.getState().activeView).toBe("meeting");
  });
});
