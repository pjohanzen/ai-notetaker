import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Suspense } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CalendarEvent, Meeting, MeetingBrief, Settings } from "../types/ipc";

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
    destroy: () => Promise.resolve(),
  }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(() => Promise.resolve(null)),
}));

import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore } from "../stores/appStore";
import { useMemoryStore } from "../stores/memoryStore";
import { useWorkflowStore } from "../stores/workflowStore";
import { CopilotPanel } from "./CopilotPanel";
import { MemoryPanel } from "./MemoryPanel";
import {
  LazyCommitmentsTab,
  LazyConfirmDialog,
  LazyCopilotPanel,
  LazyEnhancedNotes,
  LazyMeetingBriefView,
  LazyMemoryPanel,
  LazyPermissionDialog,
  LazyRecipesTab,
  LazySettingsDialog,
  RailFallback,
  TabPanelFallback,
} from "./lazy";

const SETTINGS: Settings = {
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
  copilot_enabled: true,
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

const MEETING: Meeting = {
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

const EVENT: CalendarEvent = {
  id: "ev-1",
  series_id: null,
  title: "Product review",
  starts_at: "2026-01-05T10:00:00Z",
  ends_at: "2026-01-05T11:00:00Z",
  calendar_name: "Work",
  attendees: [],
  join_service: null,
};

const BRIEF: MeetingBrief = {
  event: EVENT,
  past_meetings: [],
  open_commitments: [],
};

function defaultMock(cmd: string): unknown {
  if (cmd === "list_models") return [];
  if (cmd === "memory_status") return { chunks: 0, embedded: 0, mode: "keyword_only", reason: "Off" };
  if (cmd === "list_commitments") return [];
  if (cmd === "list_speakers") return [];
  if (cmd === "get_calendar_permission") return "granted";
  if (cmd === "list_upcoming_events") return [];
  if (cmd === "list_recipes") return [];
  if (cmd === "list_recipe_runs") return [];
  if (cmd === "list_webhooks") return [];
  if (cmd === "mcp_setup_info") {
    return {
      binary_path: "/Applications/AI Notetaker.app/Contents/MacOS/ai-notetaker-mcp",
      config_json: "{}",
      claude_config_path: "~/.claude.json",
    };
  }
  return undefined;
}

describe("QA-2: Phase 3.5 lazy parts and fallbacks", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    invokeMock.mockImplementation(async (cmd: string) => defaultMock(cmd));
    useAppStore.getState().resetForTests();
    useAppStore.setState({
      bootstrapped: true,
      settings: SETTINGS,
      secretsStatus: {
        deepgram: true,
        anthropic: true,
        openai_compatible: false,
        embeddings: false,
      },
      meetings: [MEETING],
      activeMeetingId: MEETING.id,
      activeMeeting: MEETING,
      enhancedNotes: "## Summary\n\nShipped the build [00:05].",
    });
  });

  afterEach(() => {
    cleanup();
  });

  it("loads and renders SettingsDialog and every Settings tab lazily", async () => {
    useAppStore.setState({ settingsOpen: true, settingsTab: "general" });
    render(
      <Suspense fallback={null}>
        <LazySettingsDialog />
      </Suspense>,
    );

    // General tab
    expect(await screen.findByText("Menu bar")).toBeTruthy();

    // Transcription tab
    fireEvent.click(screen.getByRole("tab", { name: "Transcription" }));
    expect(await screen.findByText("Privacy mode")).toBeTruthy();

    // AI tab
    fireEvent.click(screen.getByRole("tab", { name: "AI" }));
    expect(await screen.findByText("Note enhancement (LLM)")).toBeTruthy();

    // People tab
    fireEvent.click(screen.getByRole("tab", { name: "People" }));
    expect(await screen.findByText("Voice matching")).toBeTruthy();

    // Integrations tab
    fireEvent.click(screen.getByRole("tab", { name: "Integrations" }));
    expect(await screen.findByText("Local MCP server")).toBeTruthy();
  });

  it("loads and renders EnhancedNotes, CommitmentsTab, RecipesTab, and MeetingBriefView lazily", async () => {
    useMemoryStore.setState({ meetingCommitments: [] });
    useWorkflowStore.setState({ recipes: [], runs: [], runsMeetingId: MEETING.id });
    useAgendaStore.setState({
      selectedEventId: EVENT.id,
      activeBrief: BRIEF,
      loadingBrief: false,
      briefError: null,
    });

    render(
      <div>
        <Suspense fallback={<TabPanelFallback />}>
          <LazyEnhancedNotes />
        </Suspense>
        <Suspense fallback={<TabPanelFallback />}>
          <LazyCommitmentsTab />
        </Suspense>
        <Suspense fallback={<TabPanelFallback />}>
          <LazyRecipesTab />
        </Suspense>
        <Suspense fallback={<TabPanelFallback />}>
          <LazyMeetingBriefView />
        </Suspense>
      </div>,
    );

    expect(await screen.findByRole("article", { name: "Enhanced notes" })).toBeTruthy();
    expect(await screen.findByText(/No commitments/i)).toBeTruthy();
    expect(await screen.findByRole("button", { name: "Run recipe" })).toBeTruthy();
    expect(await screen.findByRole("heading", { name: "Product review" })).toBeTruthy();
  });

  it("loads and renders MemoryPanel, CopilotPanel, PermissionDialog, and ConfirmDialog lazily", async () => {
    render(
      <div>
        <Suspense fallback={<RailFallback title="Memory" />}>
          <LazyMemoryPanel />
        </Suspense>
        <Suspense fallback={<RailFallback title="Co-Pilot" />}>
          <LazyCopilotPanel />
        </Suspense>
        <Suspense fallback={null}>
          <LazyPermissionDialog
            missing={["microphone"]}
            message="Mic needed"
            onOpenSettings={() => {}}
            onRetry={() => {}}
            onClose={() => {}}
          />
        </Suspense>
        <Suspense fallback={null}>
          <LazyConfirmDialog
            title="Confirm action"
            body="Are you sure?"
            confirmLabel="Proceed"
            onConfirm={async () => {}}
            onCancel={() => {}}
          />
        </Suspense>
      </div>,
    );

    expect(await screen.findByRole("complementary", { name: "Memory" })).toBeTruthy();
    expect(await screen.findByRole("complementary", { name: "Co-Pilot" })).toBeTruthy();
    expect(await screen.findByText("Mic needed")).toBeTruthy();
    expect(await screen.findByRole("heading", { name: "Confirm action" })).toBeTruthy();
  });

  it("RailFallback and TabPanelFallback preserve the size classes of their holders", () => {
    const { container: fbContainer } = render(<RailFallback title="Memory" />);
    const fbAside = fbContainer.querySelector("aside");
    const fbHeader = fbContainer.querySelector("aside > div");
    const fbHeading = fbContainer.querySelector("aside h2");
    expect(fbAside).not.toBeNull();
    expect(fbHeader?.className).toContain("h-9");
    expect(fbHeading?.textContent).toBe("Memory");

    useAppStore.setState({ activeRail: "memory" });
    const { container: memContainer } = render(<MemoryPanel />);
    const memAside = memContainer.querySelector("aside");
    useAppStore.setState({ activeRail: "copilot" });
    const { container: copContainer } = render(<CopilotPanel />);
    const copAside = copContainer.querySelector("aside");

    const sizeClasses = ["h-full", "w-64", "shrink-0", "lg:w-80", "border-l", "bg-rail"];
    for (const cls of sizeClasses) {
      expect(fbAside?.className).toContain(cls);
      expect(memAside?.className).toContain(cls);
      expect(copAside?.className).toContain(cls);
    }

    const { container: tabFbContainer } = render(<TabPanelFallback />);
    const tabFbDiv = tabFbContainer.firstElementChild;
    expect(tabFbDiv?.className).toContain("flex");
    expect(tabFbDiv?.className).toContain("min-h-0");
    expect(tabFbDiv?.className).toContain("flex-1");
  });
});
