import { render, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
const listeners = new Map<string, (event: { payload: unknown }) => void>();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, callback: (event: { payload: unknown }) => void) => {
    listeners.set(name, callback);
    return Promise.resolve(() => {});
  }),
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: () => Promise.resolve(() => {}) }),
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ onCloseRequested: () => Promise.resolve(() => {}) }),
}));

import { useAppStore } from "../stores/appStore";
import { useBackendEvents } from "./useBackendEvents";

function Harness() {
  useBackendEvents(() => {});
  return null;
}

/** Every command that ran, in order, so that "copied before acknowledged" can be checked. */
function commands(): string[] {
  return invokeMock.mock.calls.map((call) => call[0] as string);
}

function callsOf(command: string): unknown[] {
  return invokeMock.mock.calls.filter((call) => call[0] === command).map((call) => call[1]);
}

function openWithUnsavedNotes(overrides: Record<string, unknown> = {}) {
  useAppStore.setState({
    activeMeetingId: "m1",
    rawNotes: "typed just before quitting",
    savedRawNotes: "saved",
    isDirty: true,
    notesVersion: 1,
    ...overrides,
  });
}

describe("flush-before-quit", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    invokeMock.mockResolvedValue(undefined);
    listeners.clear();
    useAppStore.getState().resetForTests();
  });

  it("saves the unsaved notes, then acknowledges with the same token", async () => {
    openWithUnsavedNotes();
    render(<Harness />);

    listeners.get("flush-before-quit")!({ payload: { token: 7 } });

    await waitFor(() => expect(callsOf("quit_flushed")).toEqual([{ token: 7 }]));
    expect(commands()).toEqual(["save_raw_notes", "quit_flushed"]);
    expect(callsOf("save_raw_notes")).toEqual([
      {
        id: "m1",
        rawNotes: "typed just before quitting",
        anchors: [],
        baseRawNotes: "saved",
      },
    ]);
    expect(useAppStore.getState().confirmDialog).toBeNull();
  });

  it("acknowledges at once when there is nothing to save", async () => {
    await useAppStore.getState().flushBeforeQuit(1);
    expect(commands()).toEqual(["quit_flushed"]);
  });

  it("saves what is typed while a save runs before acknowledging", async () => {
    openWithUnsavedNotes({ rawNotes: "first" });
    const saves: string[] = [];
    invokeMock.mockImplementation(async (cmd: string, args: { rawNotes: string }) => {
      if (cmd !== "save_raw_notes") return undefined;
      saves.push(args.rawNotes);
      if (saves.length === 1) useAppStore.getState().updateRawNotes("first and second", []);
      return undefined;
    });

    await useAppStore.getState().flushBeforeQuit(2);

    expect(saves).toEqual(["first", "first and second"]);
    expect(commands()).toEqual(["save_raw_notes", "save_raw_notes", "quit_flushed"]);
  });

  it("writes a copy of the notes, then acknowledges, when the save fails", async () => {
    openWithUnsavedNotes();
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "save_raw_notes") throw { kind: "storage", message: "The disk is full." };
      return "Weekly sync (unsaved notes).md";
    });

    await useAppStore.getState().flushBeforeQuit(3);

    expect(commands()).toEqual(["save_raw_notes", "save_notes_copy", "quit_flushed"]);
    expect(callsOf("save_notes_copy")).toEqual([
      { id: "m1", rawNotes: "typed just before quitting" },
    ]);
    expect(useAppStore.getState().confirmDialog).toBeNull();
  });

  it("copies the notes and saves over nothing while the changed-in-another-app banner is open", async () => {
    openWithUnsavedNotes({ externalConflict: true });

    await useAppStore.getState().flushBeforeQuit(4);

    expect(commands()).toEqual(["save_notes_copy", "quit_flushed"]);
  });

  it("acknowledges even when the copy fails too", async () => {
    openWithUnsavedNotes({ externalConflict: true });
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "save_notes_copy") throw { kind: "storage", message: "Read-only disk." };
      return undefined;
    });

    await useAppStore.getState().flushBeforeQuit(5);

    expect(commands()).toEqual(["save_notes_copy", "quit_flushed"]);
  });

  it("answers each token once", async () => {
    openWithUnsavedNotes();
    render(<Harness />);

    listeners.get("flush-before-quit")!({ payload: { token: 9 } });
    listeners.get("flush-before-quit")!({ payload: { token: 9 } });
    await waitFor(() => expect(callsOf("quit_flushed")).toHaveLength(1));
    await useAppStore.getState().flushBeforeQuit(9);
    expect(callsOf("quit_flushed")).toEqual([{ token: 9 }]);

    await useAppStore.getState().flushBeforeQuit(10);
    expect(callsOf("quit_flushed")).toEqual([{ token: 9 }, { token: 10 }]);
  });
});
