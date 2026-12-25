import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
const openMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: () => Promise.resolve(() => {}) }),
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ onCloseRequested: () => Promise.resolve(() => {}) }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: (...args: unknown[]) => openMock(...args) }));

import { formatMeetingDate } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { useModelStore } from "../stores/modelStore";
import type { AppleSpeechStatus, HealthReport, ModelInfo, Settings } from "../types/ipc";
import { RetranscribeDialog } from "./RetranscribeDialog";
import { SettingsDialog } from "./SettingsDialog";
import {
  BASE_SETTINGS,
  backend,
  makeDetail,
  makeHealthReport,
  makeMeeting,
  type Handlers,
} from "./testSupport";

function calls(command: string): unknown[] {
  return invokeMock.mock.calls.filter((call) => call[0] === command).map((call) => call[1]);
}

function savedSettings(): Settings {
  const call = invokeMock.mock.calls.find((c) => c[0] === "save_settings");
  return (call![1] as { settings: Settings }).settings;
}

function use(handlers: Handlers = {}) {
  invokeMock.mockImplementation(
    backend({
      save_settings: ({ settings }: { settings: Settings }) => settings,
      ...handlers,
    }),
  );
}

async function openTranscription() {
  render(<SettingsDialog />);
  fireEvent.click(screen.getByRole("tab", { name: "Transcription" }));
  await screen.findByText("Local engine");
}

const READY: AppleSpeechStatus = {
  availability: "ready",
  message: "Ready",
  installed_locales: 3,
  locale_installed: true,
};
const NEEDS_ASSET: AppleSpeechStatus = {
  availability: "asset_required",
  message: "The Apple Speech model for this language is not downloaded.",
  installed_locales: 3,
  locale_installed: false,
};

function makeModel(id: ModelInfo["id"], name: string, installed: boolean): ModelInfo {
  return {
    id,
    name,
    description: `${name} model`,
    size_bytes: 100,
    attribution: "MIT",
    status: installed ? { state: "installed" } : { state: "not_installed" },
  };
}

beforeEach(() => {
  invokeMock.mockReset();
  openMock.mockReset();
  useAppStore.getState().resetForTests();
  useAppStore.setState({ settings: BASE_SETTINGS, bootstrapped: true, settingsOpen: true });
  useModelStore.setState({ models: [] });
  use();
});

afterEach(() => cleanup());

describe("Settings → Transcription → local engine", () => {
  it("defaults to Whisper and saves Apple Speech through the settings form", async () => {
    use({ apple_speech_status: () => READY });
    await openTranscription();
    const whisper = screen.getByLabelText("Whisper") as HTMLInputElement;
    const apple = screen.getByLabelText("Apple Speech (on this Mac)") as HTMLInputElement;
    expect(whisper.checked).toBe(true);
    expect(apple.checked).toBe(false);
    expect(screen.queryByText("Ready")).toBeNull();

    fireEvent.click(apple);
    await screen.findByText("Ready");
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));
    await waitFor(() => expect(calls("save_settings")).toHaveLength(1));
    expect(savedSettings().local_stt_engine).toBe("apple_speech");
  });

  it("reloads the Apple Speech status when the spoken language changes", async () => {
    use({ apple_speech_status: () => READY });
    useAppStore.setState({ settings: { ...BASE_SETTINGS, stt_language: "fr" } });
    await openTranscription();
    fireEvent.click(screen.getByLabelText("Apple Speech (on this Mac)"));
    await screen.findByText("Ready");
    expect(calls("apple_speech_status")).toEqual([{ language: "fr" }]);

    fireEvent.change(screen.getByLabelText("Spoken language"), { target: { value: "de" } });
    await waitFor(() => expect(calls("apple_speech_status")).toHaveLength(2));
    expect(calls("apple_speech_status")[1]).toEqual({ language: "de" });
    await screen.findByText("Ready");
  });

  it("shows ready only when the backend says so", async () => {
    use({ apple_speech_status: () => READY });
    await openTranscription();
    fireEvent.click(screen.getByLabelText("Apple Speech (on this Mac)"));
    expect(await screen.findByText("Ready")).toBeTruthy();
  });

  it("shows the asset_required message with a Download button", async () => {
    use({ apple_speech_status: () => NEEDS_ASSET });
    await openTranscription();
    fireEvent.click(screen.getByLabelText("Apple Speech (on this Mac)"));
    expect(await screen.findByText(NEEDS_ASSET.message)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Download" })).toBeTruthy();
  });

  it("blocks Apple Speech on macOS older than 26 and shows the reason", async () => {
    const status: AppleSpeechStatus = {
      availability: "requires_macos26",
      message: "Requires macOS 26 or later",
      installed_locales: 0,
      locale_installed: false,
    };
    use({ apple_speech_status: () => status });
    await openTranscription();
    fireEvent.click(screen.getByLabelText("Apple Speech (on this Mac)"));
    await screen.findByText("Requires macOS 26 or later");
    expect((screen.getByLabelText("Apple Speech (on this Mac)") as HTMLInputElement).disabled).toBe(
      true,
    );
  });

  it("shows the unavailable status message", async () => {
    const status: AppleSpeechStatus = {
      availability: "unavailable",
      message: "Apple Speech is not supported for this language.",
      installed_locales: 0,
      locale_installed: false,
    };
    use({ apple_speech_status: () => status });
    await openTranscription();
    fireEvent.click(screen.getByLabelText("Apple Speech (on this Mac)"));
    expect(await screen.findByText(status.message)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Download" })).toBeNull();
  });

  it("never saves requires_macos26 as the active engine", async () => {
    const status: AppleSpeechStatus = {
      availability: "requires_macos26",
      message: "Requires macOS 26 or later",
      installed_locales: 0,
      locale_installed: false,
    };
    use({
      apple_speech_status: () => status,
      save_settings: ({ settings }: { settings: Settings }) => settings,
    });
    useAppStore.setState({
      settings: { ...BASE_SETTINGS, local_stt_engine: "apple_speech", stt_language: "en" },
    });
    await openTranscription();
    await screen.findByText("Requires macOS 26 or later");
    await waitFor(() =>
      expect((screen.getByLabelText("Whisper") as HTMLInputElement).checked).toBe(true),
    );
    expect(calls("apple_speech_status")).toEqual([{ language: "en" }]);
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));
    await waitFor(() => expect(calls("save_settings")).toHaveLength(1));
    expect(savedSettings().local_stt_engine).toBe("whisper");
  });

  it("downloads the Apple Speech asset, shows progress, and shows the refreshed status", async () => {
    let finishInstall!: (status: AppleSpeechStatus) => void;
    use({
      apple_speech_status: () => NEEDS_ASSET,
      install_apple_speech_asset: () =>
        new Promise<AppleSpeechStatus>((resolve) => {
          finishInstall = resolve;
        }),
    });
    useAppStore.setState({ settings: { ...BASE_SETTINGS, stt_language: "es" } });
    await openTranscription();
    fireEvent.click(screen.getByLabelText("Apple Speech (on this Mac)"));
    await screen.findByText(NEEDS_ASSET.message);
    fireEvent.click(screen.getByRole("button", { name: "Download" }));
    const busy = (await screen.findByRole("button", { name: "Downloading…" })) as HTMLButtonElement;
    expect(busy.disabled).toBe(true);
    expect(calls("install_apple_speech_asset")).toEqual([{ language: "es" }]);

    await act(async () => {
      finishInstall({ ...READY, installed_locales: 4 });
    });
    expect(await screen.findByText("Ready")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Download" })).toBeNull();
  });

  it("shows an error line when the Apple Speech download fails", async () => {
    use({
      apple_speech_status: () => NEEDS_ASSET,
      install_apple_speech_asset: () =>
        Promise.reject({ kind: "local_model", message: "The download could not start." }),
    });
    await openTranscription();
    fireEvent.click(screen.getByLabelText("Apple Speech (on this Mac)"));
    await screen.findByText(NEEDS_ASSET.message);
    fireEvent.click(screen.getByRole("button", { name: "Download" }));
    const alert = await screen.findByText("The download could not start.");
    expect(alert.getAttribute("role")).toBe("alert");
    expect((screen.getByRole("button", { name: "Download" }) as HTMLButtonElement).disabled).toBe(
      false,
    );
  });
});

describe("Transcribe again → Apple Speech", () => {
  function setupMeeting(overrides: { local_only?: boolean } = {}) {
    const meeting = makeMeeting("m1", { local_only: overrides.local_only ?? true });
    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: meeting,
      meetings: [meeting],
      retranscribeMeetingId: "m1",
      settings: { ...BASE_SETTINGS, stt_language: "fr" },
    });
    return meeting;
  }

  it("offers Apple Speech for a Local-Only meeting and sends it", async () => {
    const meeting = setupMeeting({ local_only: true });
    useModelStore.setState({ models: [] });
    use({
      apple_speech_status: () => READY,
      retranscribe_meeting: () => makeDetail(meeting),
    });
    render(<RetranscribeDialog />);
    const radio = (await screen.findByRole("radio", {
      name: "Apple Speech (on this Mac)",
    })) as HTMLInputElement;
    await waitFor(() => expect(radio.disabled).toBe(false));
    fireEvent.click(radio);
    expect(radio.checked).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Transcribe again" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("retranscribe_meeting", {
        id: "m1",
        options: { engine: { kind: "apple_speech" }, language: "fr" },
      }),
    );
  });

  it("disables Apple Speech with the status message when it is not ready", async () => {
    setupMeeting();
    use({ apple_speech_status: () => NEEDS_ASSET });
    render(<RetranscribeDialog />);
    expect(await screen.findByText(NEEDS_ASSET.message)).toBeTruthy();
    const radio = screen.getByRole("radio", {
      name: "Apple Speech (on this Mac)",
    }) as HTMLInputElement;
    expect(radio.disabled).toBe(true);
  });

  it("keeps Apple Speech available for a Local-Only meeting when no Whisper model is installed", async () => {
    const meeting = setupMeeting();
    useModelStore.setState({ models: [makeModel("whisper_base", "Whisper Base", false)] });
    use({
      apple_speech_status: () => READY,
      retranscribe_meeting: () => makeDetail(meeting),
    });
    render(<RetranscribeDialog />);
    const radio = (await screen.findByRole("radio", {
      name: "Apple Speech (on this Mac)",
    })) as HTMLInputElement;
    await waitFor(() => expect(radio.disabled).toBe(false));
    fireEvent.click(radio);
    expect((screen.getByRole("button", { name: "Transcribe again" }) as HTMLButtonElement).disabled).toBe(
      false,
    );
  });
});

describe("Settings → Health", () => {
  async function openHealthTab() {
    render(<SettingsDialog />);
    fireEvent.click(screen.getByRole("tab", { name: "Health" }));
  }

  it("shows a loading state, then the report, and Refresh reloads it", async () => {
    let resolveReport!: (report: HealthReport) => void;
    let count = 0;
    use({
      get_health_report: () =>
        new Promise<HealthReport>((resolve) => {
          count += 1;
          if (count === 1) resolveReport = resolve;
          else resolve(makeHealthReport({ app_version: "0.2.0" }));
        }),
    });
    await openHealthTab();
    expect(await screen.findByText("Loading health report…")).toBeTruthy();
    await act(async () => {
      resolveReport(makeHealthReport());
    });
    expect(await screen.findByText("App version: 0.1.0")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
    expect(await screen.findByText("App version: 0.2.0")).toBeTruthy();
    expect(calls("get_health_report")).toHaveLength(2);
  });

  it("shows an error state with Retry", async () => {
    let count = 0;
    use({
      get_health_report: () => {
        count += 1;
        if (count === 1) {
          return Promise.reject({ kind: "storage", message: "Health check failed." });
        }
        return makeHealthReport();
      },
    });
    await openHealthTab();
    const alert = await screen.findByText("Health check failed.");
    expect(alert.getAttribute("role")).toBe("alert");
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("App version: 0.1.0")).toBeTruthy();
    expect(calls("get_health_report")).toHaveLength(2);
  });

  it("renders the full report with status pills and opens the matching privacy pane", async () => {
    const report = makeHealthReport({
      permissions: { microphone: "denied", system_audio: "not_determined", calendars: "unknown" },
      privacy_mode: "local_only",
      local_stt_engine: "apple_speech",
      apple_speech: {
        availability: "asset_required",
        message: "Language model not installed.",
        installed_locales: 1,
        locale_installed: false,
      },
      installed_models: ["whisper_small", "voice_embedding"],
      mcp: {
        install_location_ok: false,
        translocated: true,
        warning: "Run the app from Applications.",
        redacted_binary_path: "/private/var/.../ai-notetaker",
        allow_local_only: true,
      },
      inbox: {
        enabled: true,
        state: "waiting",
        waiting: 2,
        existing: 1,
        redacted_path: "~/Inbox",
      },
      vault: {
        configured: true,
        accessible: true,
        watcher_state: "watching",
        redacted_path: "~/Notes",
      },
      secrets_configured: {
        deepgram: true,
        anthropic: false,
        openai_compatible: true,
        embeddings: false,
      },
      generated_at: "2026-12-25T14:30:00Z",
    });
    use({ get_health_report: () => report });
    await openHealthTab();

    await screen.findByText("Microphone");
    const micRow = screen.getByText("Microphone").closest("li")!;
    expect(within(micRow).getByText("Needs attention")).toBeTruthy();
    expect(within(micRow).getByText("Denied")).toBeTruthy();
    fireEvent.click(within(micRow).getByRole("button", { name: "Open System Settings" }));
    await waitFor(() =>
      expect(calls("open_privacy_settings")).toEqual([{ pane: "microphone" }]),
    );

    const sysRow = screen.getByText("System audio").closest("li")!;
    fireEvent.click(within(sysRow).getByRole("button", { name: "Open System Settings" }));
    await waitFor(() =>
      expect(calls("open_privacy_settings")).toEqual([
        { pane: "microphone" },
        { pane: "system_audio" },
      ]),
    );
    const calendarRow = screen.getByText("Calendar").closest("li")!;
    expect(within(calendarRow).getAllByText("Unknown")).toHaveLength(2);
    expect(within(calendarRow).queryByRole("button", { name: "Open System Settings" })).toBeNull();

    expect(screen.getByText("Default input: MacBook Microphone")).toBeTruthy();
    expect(screen.getByText("Default output: MacBook Speakers")).toBeTruthy();
    expect(screen.getByText("Vault folder is set.")).toBeTruthy();
    expect(screen.getByText("Vault folder is accessible.")).toBeTruthy();
    expect(screen.getByText("Watching for changes")).toBeTruthy();
    expect(screen.getByText("Path: ~/Notes")).toBeTruthy();
    expect(screen.getByText("Audio Inbox is on.")).toBeTruthy();
    expect(screen.getByText("Waiting")).toBeTruthy();
    expect(screen.getByText("Path: ~/Inbox")).toBeTruthy();
    expect(screen.queryByText(/Watcher: watching/)).toBeNull();
    expect(screen.queryByText(/State: waiting/)).toBeNull();
    expect(screen.getByText("Run the app from Applications.")).toBeTruthy();
    expect(screen.getByText("Running from a translocated copy.")).toBeTruthy();
    expect(screen.getByText("Schema version: 5")).toBeTruthy();
    expect(screen.getByText("Integrity: ok")).toBeTruthy();
    expect(screen.getByText("Local-Only Private")).toBeTruthy();
    expect(screen.getByText("Apple Speech (on this Mac)")).toBeTruthy();
    expect(screen.getByText("Language model not installed.")).toBeTruthy();
    expect(screen.getByText("Installed locales: 1")).toBeTruthy();
    expect(screen.getByText("Whisper Small")).toBeTruthy();
    expect(screen.queryByText("whisper_small")).toBeNull();
    expect(screen.getByText("Deepgram: set")).toBeTruthy();
    expect(screen.getByText("Anthropic: not set")).toBeTruthy();
    expect(screen.getByText("OpenAI-compatible: set")).toBeTruthy();
    expect(screen.getByText("Embeddings: not set")).toBeTruthy();
    expect(screen.getByText("App version: 0.1.0")).toBeTruthy();
    expect(screen.getByText("macOS: 26.0")).toBeTruthy();
    expect(
      screen.getByText(`Generated: ${formatMeetingDate("2026-12-25T14:30:00Z")}`),
    ).toBeTruthy();
    expect(screen.queryByText("Generated: 2026-12-25T14:30:00Z")).toBeNull();
    expect(
      screen.getByText(
        "The export leaves out transcripts, notes, titles, names, API keys and home folder paths.",
      ),
    ).toBeTruthy();
  });

  it("shows vault and inbox states as plain words and falls back for an unparseable date", async () => {
    use({
      get_health_report: () =>
        makeHealthReport({
          vault: {
            configured: false,
            accessible: false,
            watcher_state: "missing",
            redacted_path: null,
          },
          inbox: {
            enabled: true,
            state: "folder_missing",
            waiting: 0,
            existing: 0,
            redacted_path: null,
          },
          generated_at: "not-a-date",
        }),
    });
    await openHealthTab();
    expect(await screen.findByText("Vault folder is not set.")).toBeTruthy();
    expect(screen.getByText("Vault folder is not accessible.")).toBeTruthy();
    expect(screen.getAllByText("Folder not found")).toHaveLength(2);
    expect(screen.getByText("Audio Inbox is on.")).toBeTruthy();
    expect(screen.queryByText(/folder_missing/)).toBeNull();
    expect(screen.queryByText(/watcher_state|watching/)).toBeNull();
    expect(screen.getByText("Generated: not-a-date")).toBeTruthy();

    cleanup();
    use({
      get_health_report: () =>
        makeHealthReport({
          vault: {
            configured: true,
            accessible: true,
            watcher_state: "unset",
            redacted_path: "~/Vault",
          },
          inbox: {
            enabled: false,
            state: "off",
            waiting: 0,
            existing: 0,
            redacted_path: null,
          },
        }),
    });
    await openHealthTab();
    expect(await screen.findByText("Vault folder is set.")).toBeTruthy();
    const vaultRow = screen.getByText("Vault").closest("li")!;
    expect(within(vaultRow).getByText("Not set")).toBeTruthy();
    const inboxRow = screen.getByText("Audio Inbox").closest("li")!;
    expect(within(inboxRow).getByText("Audio Inbox is off.")).toBeTruthy();
    expect(within(inboxRow).getByText("Off")).toBeTruthy();
  });

  it("exports redacted diagnostics: progress, success with announce, cancel, and error", async () => {
    let finishExport!: (name: string | null) => void;
    let exportMode: "pending" | "cancel" | "error" = "pending";
    use({
      export_redacted_diagnostics: () => {
        if (exportMode === "cancel") return Promise.resolve(null);
        if (exportMode === "error") {
          return Promise.reject({ kind: "storage", message: "Could not write the export." });
        }
        return new Promise<string | null>((resolve) => {
          finishExport = resolve;
        });
      },
    });
    await openHealthTab();
    await screen.findByText("App version: 0.1.0");

    fireEvent.click(screen.getByRole("button", { name: "Export redacted diagnostics" }));
    const busy = (await screen.findByRole("button", { name: "Exporting…" })) as HTMLButtonElement;
    expect(busy.disabled).toBe(true);
    await act(async () => {
      finishExport("diagnostics-2026-12-25.json");
    });
    expect(await screen.findByText("Saved diagnostics-2026-12-25.json")).toBeTruthy();
    expect(useAppStore.getState().liveAnnouncement).toBe("Saved diagnostics-2026-12-25.json");

    exportMode = "cancel";
    fireEvent.click(screen.getByRole("button", { name: "Export redacted diagnostics" }));
    await waitFor(() =>
      expect((screen.getByRole("button", { name: "Export redacted diagnostics" }) as HTMLButtonElement).disabled).toBe(
        false,
      ),
    );
    expect(calls("export_redacted_diagnostics")).toHaveLength(2);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(useAppStore.getState().liveAnnouncement).toBe("Saved diagnostics-2026-12-25.json");

    exportMode = "error";
    fireEvent.click(screen.getByRole("button", { name: "Export redacted diagnostics" }));
    const alert = await screen.findByText("Could not write the export.");
    expect(alert.getAttribute("role")).toBe("alert");
    expect(calls("export_redacted_diagnostics")).toHaveLength(3);
  });

  it("scrolls the export confirmation into view when it appears", async () => {
    const original = Element.prototype.scrollIntoView;
    const scrolled: Element[] = [];
    const scrollIntoView = vi.fn(function (this: Element) {
      scrolled.push(this);
    });
    Element.prototype.scrollIntoView = scrollIntoView;
    try {
      use({
        get_health_report: () => makeHealthReport(),
        export_redacted_diagnostics: () => Promise.resolve("diagnostics-2026-12-25.json"),
      });
      await openHealthTab();
      await screen.findByText("App version: 0.1.0");
      fireEvent.click(screen.getByRole("button", { name: "Export redacted diagnostics" }));
      const status = await screen.findByText("Saved diagnostics-2026-12-25.json");
      expect(status.getAttribute("role")).toBe("status");
      await waitFor(() =>
        expect(scrollIntoView).toHaveBeenCalledWith({ block: "nearest" }),
      );
      expect(scrolled[scrolled.length - 1]).toBe(status);
    } finally {
      if (original === undefined) {
        delete (Element.prototype as Partial<Element>).scrollIntoView;
      } else {
        Element.prototype.scrollIntoView = original;
      }
    }
  });

  it("is reachable from the tablist with End and Home", async () => {
    render(<SettingsDialog />);
    const general = screen.getByRole("tab", { name: "General" });
    const health = screen.getByRole("tab", { name: "Health" });
    general.focus();
    fireEvent.keyDown(general, { key: "End" });
    expect(health.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(health);
    expect(await screen.findByText("App version: 0.1.0")).toBeTruthy();
    expect(calls("get_health_report")).toHaveLength(1);

    fireEvent.keyDown(health, { key: "Home" });
    expect(general.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(general);
  });
});
