import { render, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Settings } from "../types/ipc";

const unlistenSpy = vi.fn();
const resolvers: Array<(fn: () => void) => void> = [];
const handlers = new Map<string, (event: { payload: unknown }) => void>();
let closeHandler: ((event: { preventDefault: () => void }) => Promise<void>) | null = null;
const closeSpy = vi.fn(() => Promise.resolve());
const destroySpy = vi.fn(() => Promise.resolve());
const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(
    (name: string, handler: (event: { payload: unknown }) => void) => {
      handlers.set(name, handler);
      return new Promise<() => void>((resolve) => {
        resolvers.push(resolve);
      });
    },
  ),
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

import { useAppStore } from "../stores/appStore";
import { useBackendEvents } from "./useBackendEvents";

const BASE_SETTINGS: Settings = {
  vault_path: "/vault",
  stt_model: "nova-3",
  llm_provider: "anthropic",
  llm_base_url: null,
  llm_model: "",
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

function Harness() {
  useBackendEvents(() => {});
  return null;
}

describe("useBackendEvents", () => {
  beforeEach(() => {
    unlistenSpy.mockReset();
    resolvers.length = 0;
    handlers.clear();
    closeHandler = null;
    closeSpy.mockReset();
    destroySpy.mockReset();
    invokeMock.mockReset();
    useAppStore.getState().resetForTests();
  });

  it("cleans up listeners that resolve after unmount", async () => {
    const { unmount } = render(<Harness />);
    unmount();

    for (const resolve of resolvers) {
      resolve(unlistenSpy);
    }

    await waitFor(() => {
      expect(unlistenSpy).toHaveBeenCalledTimes(resolvers.length);
    });
  });

  it("prevents close synchronously and never calls close or destroy when keep-running is on", async () => {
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
      settings: { ...BASE_SETTINGS, tray_enabled: true, keep_running_in_tray: true },
      activeMeetingId: "m1",
      rawNotes: "unsaved",
      savedRawNotes: "saved",
      isDirty: true,
      notesVersion: 1,
    });

    const { unmount } = render(<Harness />);
    expect(closeHandler).not.toBeNull();

    const preventDefault = vi.fn();
    const pending = closeHandler!({ preventDefault });
    // Must happen synchronously before save_raw_notes resolves.
    expect(preventDefault).toHaveBeenCalledTimes(1);
    expect(closeSpy).not.toHaveBeenCalled();
    expect(destroySpy).not.toHaveBeenCalled();

    await waitFor(() => {
      expect(resolveSave).not.toBeNull();
    });
    resolveSave!();
    await pending;
    expect(invokeMock).toHaveBeenCalledWith("save_raw_notes", {
      id: "m1",
      rawNotes: "unsaved",
      anchors: [],
      baseRawNotes: "saved",
    });
    expect(closeSpy).not.toHaveBeenCalled();
    expect(destroySpy).not.toHaveBeenCalled();

    // Clean close while keep-running is on still calls preventDefault synchronously.
    const preventDefaultClean = vi.fn();
    await closeHandler!({ preventDefault: preventDefaultClean });
    expect(preventDefaultClean).toHaveBeenCalledTimes(1);
    expect(closeSpy).not.toHaveBeenCalled();
    expect(destroySpy).not.toHaveBeenCalled();

    unmount();
  });

  it("saves, then lets the window close, on every dirty close when keep-running is off", async () => {
    const saves: string[] = [];
    invokeMock.mockImplementation(async (cmd: string, args?: { rawNotes?: string }) => {
      if (cmd === "save_raw_notes") saves.push(args?.rawNotes ?? "");
      return undefined;
    });
    useAppStore.setState({
      settings: { ...BASE_SETTINGS, tray_enabled: true, keep_running_in_tray: false },
      activeMeetingId: "m1",
      rawNotes: "first edit",
      savedRawNotes: "initial",
      isDirty: true,
      notesVersion: 1,
    });

    const { unmount } = render(<Harness />);
    const preventDefault = vi.fn();
    await closeHandler!({ preventDefault });
    expect(saves).toEqual(["first edit"]);

    useAppStore.setState({ rawNotes: "second edit", isDirty: true, notesVersion: 2 });
    await closeHandler!({ preventDefault });
    expect(saves).toEqual(["first edit", "second edit"]);

    // Not prevented, so Tauri's wrapper destroys the window after the handler. Nothing here does.
    expect(preventDefault).not.toHaveBeenCalled();
    expect(closeSpy).not.toHaveBeenCalled();
    expect(destroySpy).not.toHaveBeenCalled();
    unmount();
  });

  it("stays open while notes are unsaved, until the person gives them up", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "save_raw_notes") throw { kind: "storage", message: "The disk is full." };
      return undefined;
    });
    useAppStore.setState({
      settings: { ...BASE_SETTINGS, tray_enabled: true, keep_running_in_tray: false },
      activeMeetingId: "m1",
      rawNotes: "only here",
      savedRawNotes: "",
      isDirty: true,
      notesVersion: 1,
    });

    const { unmount } = render(<Harness />);
    const preventDefault = vi.fn();
    await closeHandler!({ preventDefault });
    expect(preventDefault).toHaveBeenCalledTimes(1);
    expect(destroySpy).not.toHaveBeenCalled();

    const dialog = useAppStore.getState().confirmDialog;
    expect(dialog?.body).toContain("The disk is full.");
    await dialog!.onConfirm();
    expect(destroySpy).toHaveBeenCalledTimes(1);

    // Two versions of the notes: the banner's choice comes first.
    useAppStore.getState().updateRawNotes("typed after that", []);
    useAppStore.setState({ externalConflict: true, confirmDialog: null });
    await closeHandler!({ preventDefault });
    expect(preventDefault).toHaveBeenCalledTimes(2);
    expect(useAppStore.getState().noticeError).toBe("Choose Reload or Keep mine first.");
    expect(destroySpy).toHaveBeenCalledTimes(1);
    unmount();
  });

  it("updates vault status from vault-status events", () => {
    const { unmount } = render(<Harness />);
    const listener = handlers.get("vault-status");
    expect(listener).toBeDefined();

    listener!({ payload: { state: "missing" } });
    expect(useAppStore.getState().vaultStatus).toEqual({ state: "missing" });

    listener!({ payload: { state: "watching" } });
    expect(useAppStore.getState().vaultStatus).toEqual({ state: "watching" });
    unmount();
  });
});
