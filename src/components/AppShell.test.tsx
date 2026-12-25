import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MATCH_END, MATCH_START } from "../types/ipc";

const invokeMock = vi.fn();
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
  }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(() => Promise.resolve(null)),
}));

import { useAppStore } from "../stores/appStore";
import { AppShell } from "./AppShell";
import { BASE_SETTINGS, makeMeeting } from "./testSupport";

describe("AppShell states", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    useAppStore.getState().resetForTests();
  });

  afterEach(() => {
    cleanup();
  });

  it("asks for a vault folder on first run and warns when Deepgram key is missing", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "get_settings") {
        return {
          vault_path: null,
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
        };
      }
      if (cmd === "secrets_status") {
        return { deepgram: false, anthropic: false, openai_compatible: false, embeddings: false };
      }
      if (cmd === "get_permissions") {
        return { microphone: "granted", system_audio: "granted" };
      }
      if (cmd === "list_meetings") return [];
      if (cmd === "recording_state") return { meeting_id: null, elapsed_ms: 0 };
      return undefined;
    });

    render(<AppShell />);

    await waitFor(() => {
      expect(screen.getByRole("heading", { name: "Choose a vault folder" })).toBeTruthy();
    });
    expect(
      screen.getByText("Recording works, but transcription is off until you add a Deepgram key."),
    ).toBeTruthy();
  });

  it("shows permission denied dialog with System Settings and retry actions", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "get_settings") {
        return {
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
        };
      }
      if (cmd === "secrets_status") {
        return { deepgram: true, anthropic: true, openai_compatible: false, embeddings: false };
      }
      if (cmd === "get_permissions") {
        return { microphone: "denied", system_audio: "granted" };
      }
      if (cmd === "open_privacy_settings") return undefined;
      if (cmd === "request_permissions") {
        return { microphone: "granted", system_audio: "granted" };
      }
      if (cmd === "list_meetings") return [];
      if (cmd === "recording_state") return { meeting_id: null, elapsed_ms: 0 };
      return undefined;
    });

    render(<AppShell />);

    await waitFor(() => {
      expect(screen.getByRole("dialog")).toBeTruthy();
    });

    fireEvent.click(screen.getByRole("button", { name: "Open Microphone settings" }));
    expect(invokeMock).toHaveBeenCalledWith("open_privacy_settings", { pane: "microphone" });

    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
  });

  it("neutralises HTML inside search snippets", async () => {
    invokeMock.mockImplementation(async (cmd: string, args?: { query?: string }) => {
      if (cmd === "get_settings") {
        return {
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
        };
      }
      if (cmd === "secrets_status") {
        return { deepgram: true, anthropic: false, openai_compatible: false, embeddings: false };
      }
      if (cmd === "get_permissions") {
        return { microphone: "granted", system_audio: "granted" };
      }
      if (cmd === "list_meetings") return [];
      if (cmd === "recording_state") return { meeting_id: null, elapsed_ms: 0 };
      if (cmd === "search_meetings") {
        return [
          {
            meeting_id: "m1",
            meeting_title: `Search hit for ${args?.query}`,
            created_at: "2026-01-05T09:00:00Z",
            source: "transcript",
            snippet: `Saw ${MATCH_START}<img src=x onerror=alert(1)>${MATCH_END}`,
            start_ms: 15_000,
          },
        ];
      }
      return undefined;
    });

    const { container } = render(<AppShell />);
    const input = await screen.findByLabelText("Search meetings");
    fireEvent.change(input, { target: { value: "img" } });

    await waitFor(() => {
      expect(screen.getByText("<img src=x onerror=alert(1)>")).toBeTruthy();
    });
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("mark")?.textContent).toBe("<img src=x onerror=alert(1)>");
  });

  it("discards stale search responses arriving out of order", async () => {
    let resolveFirst: ((value: unknown) => void) | null = null;

    invokeMock.mockImplementation((cmd: string, args?: { query?: string }) => {
      if (cmd === "get_settings") {
        return Promise.resolve({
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
        });
      }
      if (cmd === "secrets_status") {
        return Promise.resolve({ deepgram: true, anthropic: false, openai_compatible: false, embeddings: false });
      }
      if (cmd === "get_permissions") {
        return Promise.resolve({ microphone: "granted", system_audio: "granted" });
      }
      if (cmd === "list_meetings") return Promise.resolve([]);
      if (cmd === "recording_state") return Promise.resolve({ meeting_id: null, elapsed_ms: 0 });
      if (cmd === "search_meetings") {
        if (args?.query === "first") {
          return new Promise((resolve) => {
            resolveFirst = resolve;
          });
        }
        return Promise.resolve([
          {
            meeting_id: "m2",
            meeting_title: "Latest hit",
            created_at: "2026-01-05T09:00:00Z",
            source: "title",
            snippet: "Latest hit",
            start_ms: null,
          },
        ]);
      }
      return Promise.resolve(undefined);
    });

    render(<AppShell />);
    const input = await screen.findByLabelText("Search meetings");
    fireEvent.change(input, { target: { value: "first" } });

    await waitFor(() => {
      expect(resolveFirst).not.toBeNull();
    });

    fireEvent.change(input, { target: { value: "second" } });
    await waitFor(() => {
      expect(screen.getAllByText("Latest hit").length).toBeGreaterThan(0);
    });

    resolveFirst!([
      {
        meeting_id: "m1",
        meeting_title: "Stale hit",
        created_at: "2026-01-05T08:00:00Z",
        source: "title",
        snippet: "Stale hit",
        start_ms: null,
      },
    ]);

    await new Promise((r) => setTimeout(r, 30));
    expect(screen.queryByText("Stale hit")).toBeNull();
    expect(screen.getAllByText("Latest hit").length).toBeGreaterThan(0);
  });

  it("moves selection and focus across note-view tabs with arrow, Home, and End keys", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "get_settings") return BASE_SETTINGS;
      if (cmd === "secrets_status") {
        return { deepgram: true, anthropic: true, openai_compatible: false, embeddings: false };
      }
      if (cmd === "get_permissions") return { microphone: "granted", system_audio: "granted" };
      if (cmd === "list_meetings") return [];
      if (cmd === "recording_state") return { meeting_id: null, elapsed_ms: 0 };
      return undefined;
    });
    useAppStore.setState({
      bootstrapped: true,
      settings: BASE_SETTINGS,
      activeMeeting: makeMeeting("m1"),
      activeMeetingId: "m1",
      activeTab: "notes",
    });

    render(<AppShell />);
    const tablist = await screen.findByRole("tablist", { name: "Note views" });
    const tab = (id: string) => document.getElementById(`tab-${id}`) as HTMLElement;
    const tabIds = ["notes", "enhanced", "commitments", "recipes"] as const;
    const expectActive = (id: (typeof tabIds)[number]) => {
      for (const tabId of tabIds) {
        expect(tab(tabId).getAttribute("aria-selected")).toBe(String(tabId === id));
      }
      expect(document.activeElement).toBe(tab(id));
    };

    tab("notes").focus();
    expectActive("notes");

    fireEvent.keyDown(tablist, { key: "ArrowRight" });
    expectActive("enhanced");
    fireEvent.keyDown(tablist, { key: "ArrowRight" });
    expectActive("commitments");
    fireEvent.keyDown(tablist, { key: "ArrowRight" });
    expectActive("recipes");
    fireEvent.keyDown(tablist, { key: "ArrowRight" });
    expectActive("notes");

    fireEvent.keyDown(tablist, { key: "ArrowLeft" });
    expectActive("recipes");
    fireEvent.keyDown(tablist, { key: "ArrowLeft" });
    expectActive("commitments");

    fireEvent.keyDown(tablist, { key: "End" });
    expectActive("recipes");
    fireEvent.keyDown(tablist, { key: "Home" });
    expectActive("notes");
  });
});
