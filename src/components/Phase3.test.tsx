import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  AgendaItem,
  AgendaSuggestion,
  CopilotContext,
  McpConfig,
  McpTestResult,
  Meeting,
  MeetingMarker,
  Recipe,
  RecipeRun,
  Settings,
  Webhook,
  WebhookDelivery,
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
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(() => Promise.resolve(null)),
}));

import { useBackendEvents } from "../hooks/useBackendEvents";
import { useMarkerShortcuts } from "../hooks/useMarkerShortcuts";
import { setLatestElapsedMs } from "../lib/levelBus";
import { useAppStore } from "../stores/appStore";
import { useCopilotStore } from "../stores/copilotStore";
import { usePlayerStore } from "../stores/playerStore";
import { useRecordingStore } from "../stores/recordingStore";
import { useTranscriptStore } from "../stores/transcriptStore";
import { useWorkflowStore } from "../stores/workflowStore";
import { ConfirmDialog } from "./ConfirmDialog";
import { CopilotPanel } from "./CopilotPanel";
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

const RECIPES: Recipe[] = [
  {
    id: "builtin:summary",
    name: "Executive summary",
    instructions: "Summarize concisely.",
    output_format: "markdown",
    built_in: true,
  },
  {
    id: "custom-1",
    name: "Follow-up email",
    instructions: "Draft a short follow-up email.",
    output_format: "plain_text",
    built_in: false,
  },
];

function emitEvent(name: string, payload: unknown): void {
  for (const cb of listeners.get(name) ?? []) {
    cb({ payload });
  }
}

function installClipboardMock(): ReturnType<typeof vi.fn> {
  const writeText = vi.fn(() => Promise.resolve());
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText },
    configurable: true,
  });
  return writeText;
}

describe("Phase 3 UI", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    listeners.clear();
    useAppStore.getState().resetForTests();
  });

  afterEach(() => {
    cleanup();
  });

  it("MCP: copies exact config_json, saves mcp_allow_local_only in full settings, and renders passing & failing testMcpServer", async () => {
    const writeText = installClipboardMock();
    const mcpCfg: McpConfig = {
      binary_path: "/Applications/AI Notetaker.app/Contents/MacOS/ai-notetaker",
      config_json: '{"mcpServers":{"ai-notetaker":{"command":"/Applications/AI Notetaker.app/Contents/MacOS/ai-notetaker","args":["--mcp"]}}}',
    };

    let testAttempt = 0;
    invokeMock.mockImplementation(async (cmd: string, args?: { settings?: Settings }) => {
      if (cmd === "list_models") return [];
      if (cmd === "memory_status") {
        return { chunks: 0, embedded: 0, mode: "keyword_only", reason: null };
      }
      if (cmd === "list_speakers") return [];
      if (cmd === "get_calendar_permission") return "not_determined";
      if (cmd === "mcp_config") return mcpCfg;
      if (cmd === "list_webhooks") return [];
      if (cmd === "list_webhook_deliveries") return [];
      if (cmd === "test_mcp_server") {
        testAttempt += 1;
        if (testAttempt === 1) {
          const okResult: McpTestResult = {
            ok: true,
            protocol_version: "2024-11-05",
            server_name: "ai-notetaker-mcp",
            server_version: "0.1.0",
            tools: ["list_meetings", "search_meetings"],
            elapsed_ms: 42,
            message: null,
          };
          return okResult;
        }
        const failResult: McpTestResult = {
          ok: false,
          protocol_version: null,
          server_name: null,
          server_version: null,
          tools: [],
          elapsed_ms: 15,
          message: "Vault folder is not configured.",
        };
        return failResult;
      }
      if (cmd === "save_settings") return args?.settings;
      if (cmd === "list_meetings") return [BASE_MEETING];
      return undefined;
    });

    useAppStore.setState({
      settings: BASE_SETTINGS,
      settingsOpen: true,
      settingsTab: "integrations",
    });

    render(<SettingsDialog />);

    await waitFor(() => {
      expect((screen.getByLabelText("Server binary path") as HTMLInputElement).value).toBe(
        mcpCfg.binary_path,
      );
    });

    fireEvent.click(screen.getByRole("button", { name: "Copy MCP JSON config" }));
    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith(mcpCfg.config_json);
    });

    // Passing testMcpServer
    fireEvent.click(screen.getByRole("button", { name: "Test MCP server" }));
    await waitFor(() => {
      const status = screen.getByRole("status");
      expect(status.textContent).toContain("ai-notetaker-mcp 0.1.0");
      expect(status.textContent).toContain("2024-11-05");
      expect(status.textContent).toContain("2 tools: list_meetings, search_meetings");
      expect(status.textContent).toContain("42 ms");
    });

    // Failing testMcpServer
    fireEvent.click(screen.getByRole("button", { name: "Test MCP server" }));
    await waitFor(() => {
      expect(screen.getByRole("alert").textContent).toContain("Vault folder is not configured.");
    });

    // Checkbox saves full settings object with mcp_allow_local_only: true
    fireEvent.click(screen.getByLabelText("Allow local MCP access to Local-Only meetings"));
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("save_settings", {
        settings: { ...BASE_SETTINGS, mcp_allow_local_only: true },
      });
    });
  });

  it("Webhooks: create shows signing secret once and Done removes it; webhook-delivery updates row; Retry calls retry_webhook_delivery", async () => {
    const webhook: Webhook = {
      id: "wh-1",
      name: "Archive hook",
      url: "https://hooks.example.com/notes",
      enabled: true,
      event_types: ["meeting.enhanced"],
      header_names: ["X-Team"],
      created_at: "2026-01-05T09:00:00Z",
      updated_at: "2026-01-05T09:00:00Z",
    };
    const initialDelivery: WebhookDelivery = {
      id: "del-1",
      webhook_id: "wh-1",
      meeting_id: "m1",
      recipe_run_id: null,
      event: "meeting.enhanced",
      trigger: "automatic",
      status: "pending",
      attempts: 1,
      response_status: null,
      error: null,
      created_at: "2026-01-05T09:01:00Z",
      updated_at: "2026-01-05T09:01:00Z",
    };

    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "list_models") return [];
      if (cmd === "memory_status") {
        return { chunks: 0, embedded: 0, mode: "keyword_only", reason: null };
      }
      if (cmd === "list_speakers") return [];
      if (cmd === "get_calendar_permission") return "not_determined";
      if (cmd === "mcp_config") return { binary_path: "/bin/app", config_json: "{}" };
      if (cmd === "list_webhooks") return [];
      if (cmd === "list_webhook_deliveries") return [initialDelivery];
      if (cmd === "create_webhook") {
        return { webhook, signing_secret: "whsec_test_once_only_value" };
      }
      if (cmd === "retry_webhook_delivery") {
        return { ...initialDelivery, status: "delivered", attempts: 2, response_status: 200 };
      }
      return undefined;
    });

    function Harness() {
      useBackendEvents(() => {});
      return <SettingsDialog />;
    }

    useAppStore.setState({
      settings: BASE_SETTINGS,
      settingsOpen: true,
      settingsTab: "integrations",
    });

    render(<Harness />);

    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Add webhook" })).toBeTruthy();
    });

    fireEvent.click(screen.getByRole("button", { name: "Add webhook" }));
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Archive hook" } });
    fireEvent.change(screen.getByLabelText("URL"), {
      target: { value: "https://hooks.example.com/notes" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create webhook" }));

    await waitFor(() => {
      const secretInput = screen.getByLabelText("Webhook signing secret") as HTMLInputElement;
      expect(secretInput.value).toBe("whsec_test_once_only_value");
    });
    expect(screen.getByText("Copy it now. It is not shown again.")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(screen.queryByLabelText("Webhook signing secret")).toBeNull();
    expect(document.body.textContent).not.toContain("whsec_test_once_only_value");

    // Live webhook-delivery event transitions row to failed -> Retry button appears.
    act(() => {
      emitEvent("webhook-delivery", {
        ...initialDelivery,
        status: "failed",
        attempts: 1,
        response_status: 502,
        error: "Bad gateway",
      });
    });

    await waitFor(() => {
      expect(screen.getByText("Bad gateway")).toBeTruthy();
      expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
    });

    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("retry_webhook_delivery", {
        deliveryId: "del-1",
        allowCloud: false,
      });
    });
  });

  it("Webhooks: a new signing secret is only created after confirming", async () => {
    const webhook: Webhook = {
      id: "wh-9",
      name: "CRM hook",
      url: "https://hooks.example.com/crm",
      enabled: true,
      event_types: [],
      header_names: [],
      created_at: "2026-01-05T09:00:00Z",
      updated_at: "2026-01-05T09:00:00Z",
    };
    const calls: string[] = [];
    invokeMock.mockImplementation(async (cmd: string) => {
      calls.push(cmd);
      if (cmd === "list_models") return [];
      if (cmd === "memory_status") {
        return { chunks: 0, embedded: 0, mode: "keyword_only", reason: null };
      }
      if (cmd === "list_speakers") return [];
      if (cmd === "get_calendar_permission") return "not_determined";
      if (cmd === "mcp_config") return { binary_path: "/bin/app", config_json: "{}" };
      if (cmd === "list_webhooks") return [webhook];
      if (cmd === "list_webhook_deliveries") return [];
      if (cmd === "rotate_webhook_secret") {
        return { webhook, signing_secret: "rotated_secret_value" };
      }
      return undefined;
    });

    useAppStore.setState({
      settings: BASE_SETTINGS,
      settingsOpen: true,
      settingsTab: "integrations",
    });
    render(<SettingsDialog />);

    const rotate = await screen.findByRole("button", { name: "New signing secret" });
    fireEvent.click(rotate);
    expect(calls).not.toContain("rotate_webhook_secret");
    const dialog = useAppStore.getState().confirmDialog;
    expect(dialog?.confirmLabel).toBe("Create new secret");

    await act(async () => {
      await dialog!.onConfirm();
    });
    expect(calls).toContain("rotate_webhook_secret");
    const secretInput = (await screen.findByLabelText("Webhook signing secret")) as HTMLInputElement;
    expect(secretInput.value).toBe("rotated_secret_value");
  });

  it("Webhooks on RecipesTab: Local-Only disables send with visible text; privacy_locked offers no Send once; cloud_blocked confirms then retries with allowCloud: true", async () => {
    const webhook: Webhook = {
      id: "wh-1",
      name: "Remote hook",
      url: "https://hooks.example.com/recipes",
      enabled: true,
      event_types: [],
      header_names: [],
      created_at: "2026-01-05T09:00:00Z",
      updated_at: "2026-01-05T09:00:00Z",
    };
    const run: RecipeRun = {
      id: "run-1",
      meeting_id: "m1",
      recipe_id: "builtin:summary",
      recipe_name: "Executive summary",
      output_format: "markdown",
      output: "Summary text [00:10]",
      llm_provider: "anthropic",
      llm_model: "claude-sonnet-4-5",
      created_at: "2026-01-05T10:00:00Z",
    };

    const sendCalls: Array<{ allowCloud: boolean }> = [];
    let failMode: "privacy_locked" | "cloud_blocked" = "privacy_locked";

    invokeMock.mockImplementation(async (cmd: string, args?: { allowCloud?: boolean }) => {
      if (cmd === "list_recipes") return RECIPES;
      if (cmd === "list_recipe_runs") return [run];
      if (cmd === "list_webhooks") return [webhook];
      if (cmd === "send_webhook") {
        sendCalls.push({ allowCloud: Boolean(args?.allowCloud) });
        if (!args?.allowCloud) {
          throw {
            kind: failMode,
            message:
              failMode === "privacy_locked"
                ? "Local-Only meeting cannot be sent."
                : "Blocked by Local-Only mode.",
          };
        }
        return {
          id: "del-2",
          webhook_id: "wh-1",
          meeting_id: "m1",
          recipe_run_id: "run-1",
          event: "recipe.completed",
          trigger: "manual",
          status: "delivered",
          attempts: 1,
          response_status: 200,
          error: null,
          created_at: "2026-01-05T10:05:00Z",
          updated_at: "2026-01-05T10:05:00Z",
        };
      }
      return undefined;
    });

    // 1) Local-Only meeting: button disabled with visible text, never calls send_webhook.
    useAppStore.setState({
      settings: BASE_SETTINGS,
      activeMeetingId: "m1",
      activeMeeting: { ...BASE_MEETING, local_only: true },
    });

    const { unmount } = render(<RecipesTab />);
    await waitFor(() => {
      expect(screen.getByText("Local-Only meetings never leave this Mac.")).toBeTruthy();
    });
    const disabledBtn = screen.getByRole("button", { name: "Send to webhook" }) as HTMLButtonElement;
    expect(disabledBtn.disabled).toBe(true);
    fireEvent.click(disabledBtn);
    expect(sendCalls).toHaveLength(0);
    unmount();

    // 2) Non-local-only meeting: privacy_locked shows alert and offers no ConfirmDialog.
    useAppStore.setState({
      settings: { ...BASE_SETTINGS, privacy_mode: "local_only" },
      activeMeetingId: "m1",
      activeMeeting: { ...BASE_MEETING, local_only: false },
      confirmDialog: null,
    });

    render(<RecipesTab />);
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Send to webhook" })).toBeTruthy();
    });

    fireEvent.click(screen.getByRole("button", { name: "Send to webhook" }));
    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    await waitFor(() => {
      expect(screen.getByRole("alert").textContent).toContain("Local-Only meeting cannot be sent.");
    });
    expect(useAppStore.getState().confirmDialog).toBeNull();

    // 3) cloud_blocked confirms with host, then repeats with allowCloud: true.
    failMode = "cloud_blocked";
    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    await waitFor(() => {
      expect(useAppStore.getState().confirmDialog).not.toBeNull();
    });
    const dialog = useAppStore.getState().confirmDialog!;
    expect(dialog.confirmLabel).toBe("Send once");
    expect(dialog.body).toContain("hooks.example.com");

    render(
      <ConfirmDialog
        title={dialog.title}
        body={dialog.body}
        confirmLabel={dialog.confirmLabel}
        destructive={dialog.destructive}
        onConfirm={dialog.onConfirm}
        onCancel={() => useAppStore.getState().setConfirmDialog(null)}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Send once" }));

    await waitFor(() => {
      expect(sendCalls).toEqual([
        { allowCloud: false },
        { allowCloud: false },
        { allowCloud: true },
      ]);
    });
  });

  it("Recipes: choosing another recipe runs that id, [MM:SS] calls playFrom, hostile HTML renders as text across formats, Copy writes raw output, and raw notes stay untouched", async () => {
    const writeText = installClipboardMock();
    const hostileMd = '<img src=x onerror="alert(1)"> <script>x()</script> Cited at [01:30].';
    const hostilePlain = '<img src=x onerror="alert(2)"> <script>y()</script> Plain at [02:00].';
    const hostileJson = JSON.stringify({ note: '<img src=x onerror="alert(3)"> <script>z()</script>' });

    const existingRuns: RecipeRun[] = [
      {
        id: "r-md",
        meeting_id: "m1",
        recipe_id: "builtin:summary",
        recipe_name: "Executive summary",
        output_format: "markdown",
        output: hostileMd,
        llm_provider: "anthropic",
        llm_model: "claude-sonnet-4-5",
        created_at: "2026-01-05T10:03:00Z",
      },
      {
        id: "r-plain",
        meeting_id: "m1",
        recipe_id: "custom-1",
        recipe_name: "Follow-up email",
        output_format: "plain_text",
        output: hostilePlain,
        llm_provider: "anthropic",
        llm_model: "claude-sonnet-4-5",
        created_at: "2026-01-05T10:02:00Z",
      },
      {
        id: "r-json",
        meeting_id: "m1",
        recipe_id: "custom-json",
        recipe_name: "Structured JSON",
        output_format: "json",
        output: hostileJson,
        llm_provider: "anthropic",
        llm_model: "claude-sonnet-4-5",
        created_at: "2026-01-05T10:01:00Z",
      },
    ];

    invokeMock.mockImplementation(async (cmd: string, args?: { recipeId?: string }) => {
      if (cmd === "list_recipes") return RECIPES;
      if (cmd === "list_recipe_runs") return existingRuns;
      if (cmd === "list_webhooks") return [];
      if (cmd === "run_recipe") {
        return {
          id: "r-new",
          meeting_id: "m1",
          recipe_id: args?.recipeId ?? "custom-1",
          recipe_name: "Follow-up email",
          output_format: "plain_text",
          output: "Fresh output [00:45]",
          llm_provider: "anthropic",
          llm_model: "claude-sonnet-4-5",
          created_at: "2026-01-05T10:10:00Z",
        };
      }
      return undefined;
    });

    useAppStore.setState({
      settings: BASE_SETTINGS,
      activeMeetingId: "m1",
      activeMeeting: BASE_MEETING,
      rawNotes: "- untouched raw note",
    });

    const { container } = render(<RecipesTab />);

    await waitFor(() => {
      expect(screen.getByText("Structured JSON")).toBeTruthy();
    });

    // No raw img or script tags anywhere in DOM.
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("[onerror]")).toBeNull();
    expect(container.textContent).toContain('<img src=x onerror="alert(2)">');
    expect(container.textContent).toContain('<img src=x onerror=\\"alert(3)\\">');

    // Clicking [01:30] in markdown and [02:00] in plain_text calls playFrom with right ms.
    fireEvent.click(screen.getByRole("button", { name: "Play from 01:30" }));
    expect(usePlayerStore.getState().request).toMatchObject({
      meetingId: "m1",
      startMs: 90_000,
    });

    fireEvent.click(screen.getByRole("button", { name: "Play from 02:00" }));
    expect(usePlayerStore.getState().request).toMatchObject({
      meetingId: "m1",
      startMs: 120_000,
    });

    // Copy writes raw output.
    fireEvent.click(screen.getByRole("button", { name: "Copy JSON" }));
    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith(hostileJson);
    });

    // Choosing a different recipe runs that id and leaves raw notes untouched.
    fireEvent.change(screen.getByLabelText("Recipe"), { target: { value: "custom-1" } });
    fireEvent.click(screen.getByRole("button", { name: "Run recipe" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("run_recipe", {
        meetingId: "m1",
        recipeId: "custom-1",
        allowCloud: false,
      });
    });
    expect(useAppStore.getState().rawNotes).toBe("- untouched raw note");
  });

  it("Co-pilot shortcuts: Cmd+Shift+D and Cmd+Shift+A create markers while recording and do nothing otherwise", async () => {
    const markerCalls: Array<{
      meetingId: string;
      kind: string;
      timestampMs: number;
      text: string;
    }> = [];

    invokeMock.mockImplementation(
      async (
        cmd: string,
        args?: { meetingId: string; kind: string; timestampMs: number; text: string },
      ) => {
        if (cmd === "create_marker") {
          markerCalls.push(args!);
          const created: MeetingMarker = {
            id: `mk-${markerCalls.length}`,
            meeting_id: args!.meetingId,
            kind: args!.kind as "decision" | "action",
            timestamp_ms: args!.timestampMs,
            text: args!.text,
            commitment_id: args!.kind === "action" ? "c-1" : null,
            created_at: "2026-01-05T09:05:00Z",
          };
          return created;
        }
        if (cmd === "get_meeting") {
          return {
            meeting: BASE_MEETING,
            raw_notes: "- Ship Friday",
            enhanced_notes: null,
            segments: [],
            anchors: [],
            speakers: [],
            attendees: [],
            enhanced_origins: [],
          };
        }
        if (cmd === "list_commitments") return [];
        return undefined;
      },
    );

    function ShortcutHarness() {
      useMarkerShortcuts();
      return <NotesEditor />;
    }

    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: BASE_MEETING,
      rawNotes: "- Ship on Friday",
    });

    render(<ShortcutHarness />);
    const textarea = screen.getByLabelText("My notes") as HTMLTextAreaElement;
    textarea.focus();
    textarea.setSelectionRange(5, 5);

    // Not recording -> neither shortcut does anything.
    fireEvent.keyDown(window, { key: "d", metaKey: true, shiftKey: true });
    fireEvent.keyDown(window, { key: "a", metaKey: true, shiftKey: true });
    expect(markerCalls).toHaveLength(0);

    // Recording -> Cmd+Shift+D creates decision with stripped bullet and elapsed ms.
    useRecordingStore.getState().applyRecordingState({ meeting_id: "m1", elapsed_ms: 75_000 });
    setLatestElapsedMs(75_000);

    fireEvent.keyDown(window, { key: "d", metaKey: true, shiftKey: true });
    await waitFor(() => {
      expect(markerCalls).toHaveLength(1);
    });
    expect(markerCalls[0]).toEqual({
      meetingId: "m1",
      kind: "decision",
      timestampMs: 75_000,
      text: "Ship on Friday",
    });

    // Blur notes editor -> falls back to latest final transcript line for Cmd+Shift+A.
    textarea.blur();
    useTranscriptStore.getState().setMeetingTranscript("m1", [
      {
        id: "seg-1",
        meeting_id: "m1",
        track: "others",
        speaker_label: "Speaker 1",
        start_ms: 70_000,
        end_ms: 74_000,
        text: "Send the launch checklist",
        is_final: true,
      },
    ]);
    setLatestElapsedMs(80_000);

    fireEvent.keyDown(window, { key: "a", metaKey: true, shiftKey: true });
    await waitFor(() => {
      expect(markerCalls).toHaveLength(2);
    });
    expect(markerCalls[1]).toEqual({
      meetingId: "m1",
      kind: "action",
      timestampMs: 80_000,
      text: "Send the launch checklist",
    });

    // Another meeting is recording while m1 is open: m1's notes line never becomes its
    // marker, and a long transcript line is cut to what Rust accepts.
    const longLine = `${"word ".repeat(150)}end`;
    useRecordingStore.getState().applyRecordingState({ meeting_id: "m2", elapsed_ms: 90_000 });
    useTranscriptStore.setState({ latestFinalTextByMeeting: { m2: longLine } });
    setLatestElapsedMs(90_000);
    textarea.focus();
    textarea.setSelectionRange(5, 5);

    fireEvent.keyDown(window, { key: "d", metaKey: true, shiftKey: true });
    await waitFor(() => {
      expect(markerCalls).toHaveLength(3);
    });
    expect(markerCalls[2]!.meetingId).toBe("m2");
    expect(markerCalls[2]!.text).not.toContain("Ship on Friday");
    expect([...markerCalls[2]!.text].length).toBeLessThanOrEqual(500);
    expect(markerCalls[2]!.text.endsWith("…")).toBe(true);
  });

  it("Co-pilot rail: caps cards at 2, ignores other meetings, checks off suggestion with timestamp_ms, preserves focus, and handles opt-in", async () => {
    const agendaItem: AgendaItem = {
      id: "ag-1",
      owner: { kind: "meeting", meeting_id: "m1" },
      position: 0,
      text: "Review Q3 budget",
      checked: false,
      checked_at_ms: null,
      source: "calendar",
    };

    invokeMock.mockImplementation(
      async (
        cmd: string,
        args?: { settings?: Settings; id?: string; checked?: boolean; checkedAtMs?: number | null },
      ) => {
        if (cmd === "agenda_items") return [agendaItem];
        if (cmd === "list_markers") return [];
        if (cmd === "copilot_context") return { meeting_id: "m1", cards: [] };
        if (cmd === "set_agenda_item_checked") {
          return [{ ...agendaItem, checked: Boolean(args?.checked), checked_at_ms: args?.checkedAtMs ?? null }];
        }
        if (cmd === "save_settings") return args?.settings;
        if (cmd === "list_meetings") return [BASE_MEETING];
        if (cmd === "memory_status") {
          return { chunks: 0, embedded: 0, mode: "keyword_only", reason: null };
        }
        return undefined;
      },
    );

    function CopilotHarness() {
      useBackendEvents(() => {});
      return (
        <div>
          <input aria-label="Focus keeper" />
          <CopilotPanel />
        </div>
      );
    }

    useAppStore.setState({
      settings: { ...BASE_SETTINGS, copilot_enabled: false },
      activeMeetingId: "m1",
      activeMeeting: BASE_MEETING,
      activeRail: "copilot",
    });
    useRecordingStore.getState().applyRecordingState({ meeting_id: "m1", elapsed_ms: 120_000 });

    render(<CopilotHarness />);

    // With copilot_enabled false: no cards, "Turn on" saves setting.
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Turn on" })).toBeTruthy();
    });
    expect(screen.queryByText("Card 1 excerpt")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Turn on" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("save_settings", {
        settings: { ...BASE_SETTINGS, copilot_enabled: true },
      });
    });

    // Keep focus on an unrelated input while events arrive.
    const focusKeeper = screen.getByLabelText("Focus keeper");
    focusKeeper.focus();
    expect(document.activeElement).toBe(focusKeeper);

    // Event for another meeting is ignored; 3 cards for this meeting render 2.
    const otherMeetingCtx: CopilotContext = {
      meeting_id: "m-other",
      cards: [
        {
          citation: {
            meeting_id: "m-99",
            meeting_title: "Other meeting",
            created_at: "2026-01-01T09:00:00Z",
            start_ms: 10_000,
            has_audio: true,
          },
          excerpt: "Should not appear",
          matched_terms: ["other"],
          shared_attendees: 1,
        },
      ],
    };

    const threeCardsCtx: CopilotContext = {
      meeting_id: "m1",
      cards: [1, 2, 3].map((n) => ({
        citation: {
          meeting_id: `past-${n}`,
          meeting_title: `Past meeting ${n}`,
          created_at: "2026-01-01T09:00:00Z",
          start_ms: n * 10_000,
          has_audio: true,
        },
        excerpt: `Card ${n} excerpt`,
        matched_terms: [`term${n}`],
        shared_attendees: n,
      })),
    };

    const suggestion: AgendaSuggestion = {
      meeting_id: "m1",
      item_id: "ag-1",
      segment_id: "seg-2",
      timestamp_ms: 724_000,
      matched_terms: ["budget", "launch"],
    };

    act(() => {
      emitEvent("copilot-context", otherMeetingCtx);
      emitEvent("copilot-context", threeCardsCtx);
      emitEvent("agenda-suggestion", suggestion);
    });

    await waitFor(() => {
      expect(screen.getByText("Card 1 excerpt")).toBeTruthy();
      expect(screen.getByText("Card 2 excerpt")).toBeTruthy();
    });
    expect(screen.queryByText("Card 3 excerpt")).toBeNull();
    expect(screen.queryByText("Should not appear")).toBeNull();
    expect(document.activeElement).toBe(focusKeeper);

    // "Check off" on suggestion calls set_agenda_item_checked with its timestamp_ms.
    expect(screen.getByText("Heard at 12:04: budget, launch")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Check off" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("set_agenda_item_checked", {
        id: "ag-1",
        checked: true,
        checkedAtMs: 724_000,
      });
    });
  });

  it("Voice matching: choosing Strict and saving sends voice_strictness: 'strict'", async () => {
    invokeMock.mockImplementation(async (cmd: string, args?: { settings?: Settings }) => {
      if (cmd === "list_models") return [];
      if (cmd === "memory_status") {
        return { chunks: 0, embedded: 0, mode: "keyword_only", reason: null };
      }
      if (cmd === "list_speakers") return [];
      if (cmd === "get_calendar_permission") return "not_determined";
      if (cmd === "save_settings") return args?.settings;
      if (cmd === "list_meetings") return [BASE_MEETING];
      return undefined;
    });

    useAppStore.setState({
      settings: BASE_SETTINGS,
      settingsOpen: true,
      settingsTab: "people",
    });

    render(<SettingsDialog />);

    fireEvent.click(await screen.findByLabelText(/Strict/i));
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("save_settings", {
        settings: { ...BASE_SETTINGS, voice_strictness: "strict" },
      });
    });
  });

  it("appStore.resetForTests resets both workflowStore and copilotStore", () => {
    useWorkflowStore.setState({
      recipes: RECIPES,
      runsMeetingId: "m1",
      webhooks: [
        {
          id: "wh-1",
          name: "Hook",
          url: "https://example.com/hook",
          enabled: true,
          event_types: [],
          header_names: [],
          created_at: "2026-01-05T09:00:00Z",
          updated_at: "2026-01-05T09:00:00Z",
        },
      ],
    });
    useCopilotStore.setState({
      markersMeetingId: "m1",
      markerNotice: "Notice",
      cardsByMeeting: { m1: [] },
    });

    useAppStore.getState().resetForTests();

    expect(useWorkflowStore.getState().recipes).toEqual([]);
    expect(useWorkflowStore.getState().runsMeetingId).toBeNull();
    expect(useWorkflowStore.getState().webhooks).toEqual([]);
    expect(useCopilotStore.getState().markersMeetingId).toBeNull();
    expect(useCopilotStore.getState().markerNotice).toBeNull();
    expect(useCopilotStore.getState().cardsByMeeting).toEqual({});
  });
});
