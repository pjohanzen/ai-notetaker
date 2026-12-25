import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
const openMock = vi.fn();
const listeners = new Map<string, (event: { payload: unknown }) => void>();
const unlisteners = new Map<string, ReturnType<typeof vi.fn>>();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, callback: (event: { payload: unknown }) => void) => {
    listeners.set(name, callback);
    const unlisten = vi.fn();
    unlisteners.set(name, unlisten);
    return Promise.resolve(unlisten);
  }),
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: () => Promise.resolve(() => {}) }),
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ onCloseRequested: () => Promise.resolve(() => {}) }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: (...args: unknown[]) => openMock(...args) }));

import { useBackendEvents } from "../hooks/useBackendEvents";
import { useAppStore } from "../stores/appStore";
import { useSpacesStore } from "../stores/spacesStore";
import type {
  Settings,
  VoiceTypingEvent,
  VoiceTypingHealth,
} from "../types/ipc";
import { SettingsDialog } from "./SettingsDialog";
import { SettingsHealthTab } from "./SettingsHealthTab";
import { BASE_SETTINGS, backend, makeHealthReport, makeSpace, type Handlers } from "./testSupport";

function use(handlers: Handlers = {}) {
  invokeMock.mockImplementation(
    backend({
      save_settings: ({ settings }: { settings: Settings }) => settings,
      ...handlers,
    }),
  );
}

function calls(command: string): unknown[] {
  return invokeMock.mock.calls.filter((call) => call[0] === command).map((call) => call[1]);
}

function savedSettings(): Settings {
  const call = invokeMock.mock.calls.find((c) => c[0] === "save_settings");
  return (call![1] as { settings: Settings }).settings;
}

function voiceHealth(overrides: Partial<VoiceTypingHealth> = {}): VoiceTypingHealth {
  return {
    enabled: true,
    accessibility_granted: false,
    status: "clipboard_fallback",
    engine: "whisper",
    hotkey: "ctrl_option_d",
    mode: "toggle",
    ...overrides,
  };
}

beforeEach(() => {
  invokeMock.mockReset();
  openMock.mockReset();
  listeners.clear();
  unlisteners.clear();
  useAppStore.getState().resetForTests();
  useAppStore.setState({ settings: BASE_SETTINGS, bootstrapped: true, settingsOpen: true });
  useSpacesStore.setState({ spaces: [makeSpace("Clients"), makeSpace("Clients/Acme")] });
  use();
});

afterEach(() => cleanup());

describe("Settings → General → Voice Typing and Quick Voice Memo", () => {
  it("keeps Voice Typing off by default and never asks for Accessibility on mount", async () => {
    use({
      voice_typing_status: () => voiceHealth(),
      request_accessibility_permission: () => true,
    });
    render(<SettingsDialog />);
    const enable = (await screen.findByLabelText(
      "Enable local Voice Typing",
    )) as HTMLInputElement;
    expect(enable.checked).toBe(false);
    expect(screen.queryByLabelText("Dictation shortcut")).toBeNull();
    expect(screen.queryByLabelText("Hold to dictate")).toBeNull();
    expect(screen.queryByLabelText("Local dictation engine")).toBeNull();
    expect(screen.queryByRole("button", { name: "Grant Accessibility" })).toBeNull();
    expect(calls("request_accessibility_permission")).toEqual([]);
    expect(calls("voice_typing_status")).toEqual([]);
  });

  it("reveals the controls when opted in, and grants or opens Accessibility explicitly", async () => {
    let granted = false;
    use({
      voice_typing_status: () =>
        voiceHealth({
          accessibility_granted: granted,
          status: granted ? "ready" : "clipboard_fallback",
        }),
      request_accessibility_permission: () => {
        granted = true;
        return true;
      },
    });
    render(<SettingsDialog />);
    const enable = (await screen.findByLabelText(
      "Enable local Voice Typing",
    )) as HTMLInputElement;
    fireEvent.click(enable);
    expect(enable.checked).toBe(true);

    const hotkey = (await screen.findByLabelText("Dictation shortcut")) as HTMLSelectElement;
    expect([...hotkey.options].map((o) => o.textContent)).toEqual([
      "None",
      "⌃⌥D",
      "⌃⌥⌘D",
      "⌥⇧⌘D",
    ]);
    expect(screen.getByLabelText("Toggle")).toBeTruthy();
    expect(screen.getByLabelText("Hold to dictate")).toBeTruthy();
    const engine = screen.getByLabelText("Local dictation engine") as HTMLSelectElement;
    expect([...engine.options].map((o) => o.textContent)).toEqual([
      "Follow Local-Only engine",
      "Whisper (whisper.cpp)",
      "Apple Speech (macOS 26+)",
    ]);

    expect(
      await screen.findByText(
        "Accessibility not granted — dictated text copies to your clipboard (press Cmd+V).",
      ),
    ).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Open Accessibility Settings" }));
    await waitFor(() =>
      expect(calls("open_privacy_settings")).toEqual([{ pane: "accessibility" }]),
    );

    fireEvent.click(screen.getByRole("button", { name: "Grant Accessibility" }));
    await waitFor(() => expect(calls("request_accessibility_permission")).toHaveLength(1));
    await waitFor(() => expect(calls("voice_typing_status")).toHaveLength(2));
    expect(
      await screen.findByText(
        "Accessibility granted — dictated text pastes directly and restores your clipboard.",
      ),
    ).toBeTruthy();
    expect(useAppStore.getState().liveAnnouncement).toBe("Accessibility granted");
  });

  it("saves the Quick Voice Memo Space and Voice Typing choices with the form", async () => {
    use({ voice_typing_status: () => voiceHealth() });
    render(<SettingsDialog />);
    const memoSpace = (await screen.findByLabelText(
      "Quick Voice Memo Space",
    )) as HTMLSelectElement;
    expect(memoSpace.value).toBe("general");
    expect([...memoSpace.options].map((o) => o.textContent)).toEqual([
      "Vault folder",
      "Clients",
      "Clients/Acme",
    ]);
    fireEvent.change(memoSpace, { target: { value: "space:Clients/Acme" } });

    fireEvent.click(screen.getByLabelText("Enable local Voice Typing"));
    fireEvent.change(await screen.findByLabelText("Dictation shortcut"), {
      target: { value: "ctrl_option_cmd_d" },
    });
    fireEvent.click(screen.getByLabelText("Hold to dictate"));
    fireEvent.change(screen.getByLabelText("Local dictation engine"), {
      target: { value: "apple_speech" },
    });
    await screen.findByText(
      "Accessibility not granted — dictated text copies to your clipboard (press Cmd+V).",
    );

    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));
    await waitFor(() => expect(calls("save_settings")).toHaveLength(1));
    expect(savedSettings()).toEqual({
      ...BASE_SETTINGS,
      voice_memo_space: "Clients/Acme",
      voice_typing_enabled: true,
      voice_typing_hotkey: "ctrl_option_cmd_d",
      voice_typing_mode: "hold",
      voice_typing_engine: "apple_speech",
    });
  });

  it("keeps an unknown saved Quick Voice Memo Space selectable and intact", async () => {
    useAppStore.setState({
      settings: { ...BASE_SETTINGS, voice_memo_space: "Gone/Space" },
    });
    render(<SettingsDialog />);
    const memoSpace = (await screen.findByLabelText(
      "Quick Voice Memo Space",
    )) as HTMLSelectElement;
    expect(memoSpace.value).toBe("space:Gone/Space");
    expect([...memoSpace.options].map((o) => o.textContent)).toContain("Gone/Space");
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));
    await waitFor(() => expect(calls("save_settings")).toHaveLength(1));
    expect(savedSettings().voice_memo_space).toBe("Gone/Space");
  });
});

describe("Settings → Health → Voice Typing", () => {
  it("shows Disabled when omitted on older reports", async () => {
    use({ get_health_report: () => makeHealthReport() });
    render(<SettingsHealthTab />);
    const row = (await screen.findByText("Voice Typing")).closest("li")!;
    expect(within(row).getByText("Unknown")).toBeTruthy();
    expect(within(row).getByText("Disabled (opt-in in Settings → General).")).toBeTruthy();
    expect(within(row).queryByRole("button")).toBeNull();
  });

  it("shows Ready with its engine and mode summary", async () => {
    use({
      get_health_report: () =>
        makeHealthReport({
          voice_typing: voiceHealth({
            status: "ready",
            accessibility_granted: true,
            engine: "apple_speech",
            mode: "hold",
          }),
        }),
    });
    render(<SettingsHealthTab />);
    const row = (await screen.findByText("Voice Typing")).closest("li")!;
    expect(within(row).getByText("OK")).toBeTruthy();
    expect(
      within(row).getByText("Ready — auto-paste enabled with clipboard restore."),
    ).toBeTruthy();
    expect(within(row).getByText(/Engine: Apple Speech \(on this Mac\)/)).toBeTruthy();
    expect(within(row).getByText(/Mode: Hold to dictate/)).toBeTruthy();
    expect(within(row).queryByRole("button")).toBeNull();
  });

  it("shows clipboard fallback and opens the Accessibility pane", async () => {
    use({
      get_health_report: () =>
        makeHealthReport({
          voice_typing: voiceHealth({
            status: "clipboard_fallback",
            accessibility_granted: false,
          }),
        }),
    });
    render(<SettingsHealthTab />);
    const row = (await screen.findByText("Voice Typing")).closest("li")!;
    expect(within(row).getByText("Needs attention")).toBeTruthy();
    expect(
      within(row).getByText("Clipboard fallback — Accessibility not granted."),
    ).toBeTruthy();
    fireEvent.click(within(row).getByRole("button", { name: "Open System Settings" }));
    await waitFor(() =>
      expect(calls("open_privacy_settings")).toEqual([{ pane: "accessibility" }]),
    );
  });
});

describe("useBackendEvents → voice-typing-status", () => {
  function Events() {
    useBackendEvents(() => {});
    return null;
  }

  it("announces clipboard fallback without touching notes and cleans up on unmount", async () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      useAppStore.setState({
        rawNotes: "unsaved notes",
        savedRawNotes: "saved",
        isDirty: true,
        notesVersion: 1,
      });
      const { unmount } = render(<Events />);
      const listener = listeners.get("voice-typing-status");
      expect(listener).toBeDefined();

      const payload: VoiceTypingEvent = {
        state: "idle",
        pasted: false,
        clipboard_fallback: true,
        message: "Dictation copied — press Cmd+V",
      };
      act(() => listener!({ payload }));

      expect(useAppStore.getState().liveAnnouncement).toBe("Dictation copied — press Cmd+V");
      expect(useAppStore.getState().rawNotes).toBe("unsaved notes");
      expect(useAppStore.getState().isDirty).toBe(true);

      unmount();
      await waitFor(() => expect(unlisteners.get("voice-typing-status")).toHaveBeenCalled());
      expect(errorSpy).not.toHaveBeenCalled();
    } finally {
      errorSpy.mockRestore();
    }
  });
});
