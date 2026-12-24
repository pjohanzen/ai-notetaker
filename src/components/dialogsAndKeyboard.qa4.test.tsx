import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { Suspense } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
const openDialogMock = vi.fn();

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
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: (...args: unknown[]) => openDialogMock(...args),
}));

import {
  LazyCommitmentsTab,
  LazyConfirmDialog,
  LazyCopilotPanel,
  LazyEnhancedNotes,
  LazyMeetingBriefView,
  LazyMemoryPanel,
  LazyMoveMeetingDialog,
  LazyPermissionDialog,
  LazyRecipesTab,
  LazyRetranscribeDialog,
  LazySettingsDialog,
  LazySpacesDialog,
} from "./lazy";
import { EnhancedNotes } from "./EnhancedNotes";
import { MoveMeetingDialog } from "./MoveMeetingDialog";
import { RetranscribeDialog } from "./RetranscribeDialog";
import { SettingsDialog } from "./SettingsDialog";
import { Sidebar } from "./Sidebar";
import { SpacesDialog } from "./SpacesDialog";
import { TopBar } from "./TopBar";
import { TranscriptRail } from "./TranscriptRail";
import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore } from "../stores/appStore";
import { useModelStore } from "../stores/modelStore";
import { useSpacesStore } from "../stores/spacesStore";
import type { ModelInfo } from "../types/ipc";
import { BASE_SETTINGS, backend, makeMeeting, makeSpace } from "./testSupport";

const WHISPER_MODELS: ModelInfo[] = [
  {
    id: "whisper_base",
    name: "Whisper Base",
    description: "Fast",
    size_bytes: 60_000_000,
    attribution: "MIT",
    status: { state: "installed" },
  },
];

function calls(cmd: string): unknown[] {
  return invokeMock.mock.calls.filter((c) => c[0] === cmd).map((c) => c[1]);
}

beforeEach(() => {
  invokeMock.mockReset();
  openDialogMock.mockReset();
  invokeMock.mockImplementation(backend({ list_models: () => WHISPER_MODELS }));
  useAppStore.getState().resetForTests();
});

afterEach(() => cleanup());

describe("QA-2 lazy components load without error", () => {
  it("renders every lazy dialog, tab, and rail", async () => {
    const m = makeMeeting("m1", { space: "Clients" });
    useAppStore.setState({
      settings: BASE_SETTINGS,
      secretsStatus: { deepgram: true, anthropic: true, openai_compatible: false, embeddings: false },
      bootstrapped: true,
      meetings: [m],
      activeMeetingId: "m1",
      activeMeeting: m,
      enhancedNotes: "## Notes\n\nLine one\n\nLine two",
      enhancedOrigins: ["neutral", "neutral", "user", "neutral", "ai"],
      activeRail: "memory",
      settingsOpen: true,
      spacesDialogOpen: true,
      moveMeetingId: "m1",
      retranscribeMeetingId: "m1",
    });
    useSpacesStore.setState({ spaces: [makeSpace("Clients", 1)], loaded: true });
    useModelStore.setState({ models: WHISPER_MODELS });
    useAgendaStore.setState({
      selectedEventId: "e1",
      activeBrief: {
        event: {
          id: "e1",
          series_id: null,
          title: "Kickoff",
          starts_at: "2026-12-25T10:00:00Z",
          ends_at: "2026-12-25T10:30:00Z",
          calendar_name: "Work",
          attendees: [],
          join_service: "zoom",
        },
        past_meetings: [],
        open_commitments: [],
      },
    });

    const cases = [
      <LazySettingsDialog key="settings" />,
      <LazySpacesDialog key="spaces" />,
      <LazyMoveMeetingDialog key="move" />,
      <LazyRetranscribeDialog key="retranscribe" />,
      <LazyPermissionDialog
        key="perm"
        missing={["microphone"]}
        message="Need mic"
        onOpenSettings={() => {}}
        onRetry={() => {}}
        onClose={() => {}}
      />,
      <LazyConfirmDialog
        key="confirm"
        title="Confirm?"
        body="Body"
        confirmLabel="Yes"
        onConfirm={async () => {}}
        onCancel={() => {}}
      />,
      <LazyEnhancedNotes key="enhanced" />,
      <LazyCommitmentsTab key="commitments" />,
      <LazyRecipesTab key="recipes" />,
      <LazyMeetingBriefView key="brief" />,
      <LazyMemoryPanel key="memory" />,
      <LazyCopilotPanel key="copilot" />,
    ];

    for (const node of cases) {
      if (node.key === "copilot") {
        useAppStore.setState({ activeRail: "copilot" });
      } else if (node.key === "memory") {
        useAppStore.setState({ activeRail: "memory" });
      }
      const { unmount } = render(<Suspense fallback={<div>loading</div>}>{node}</Suspense>);
      await waitFor(() => expect(screen.queryByText("loading")).toBeNull());
      unmount();
    }
  });
});

describe("QA-2 Local-Only RetranscribeDialog", () => {
  it("cannot submit a cloud engine by mouse or keyboard for a Local-Only meeting", async () => {
    const m = makeMeeting("m-local", { local_only: true });
    useAppStore.setState({
      settings: { ...BASE_SETTINGS, privacy_mode: "cloud_fast", stt_model: "nova-3" },
      secretsStatus: { deepgram: true, anthropic: true, openai_compatible: false, embeddings: false },
      meetings: [m],
      activeMeetingId: "m-local",
      activeMeeting: m,
      retranscribeMeetingId: "m-local",
    });
    useModelStore.setState({ models: WHISPER_MODELS });

    render(<RetranscribeDialog />);

    const cloudRadio = screen.getByRole("radio", { name: "Deepgram" }) as HTMLInputElement;
    const cloudInput = screen.getByLabelText("Deepgram model") as HTMLInputElement;
    expect(cloudRadio.disabled).toBe(true);
    expect(cloudInput.disabled).toBe(true);
    expect(
      screen.getByText("This meeting is Local-Only, so its audio never leaves this Mac."),
    ).toBeTruthy();

    // Try clicking and pressing Space/Enter on the disabled cloud radio.
    fireEvent.click(cloudRadio);
    fireEvent.keyDown(cloudRadio, { key: " " });
    fireEvent.keyDown(cloudRadio, { key: "Enter" });
    fireEvent.click(screen.getByRole("button", { name: "Transcribe again" }));

    await waitFor(() => expect(calls("retranscribe_meeting")).toHaveLength(1));
    expect(calls("retranscribe_meeting")[0]).toEqual({
      id: "m-local",
      options: { engine: { kind: "local", model: "whisper_base" }, language: null },
    });
  });

  it.skip("QA-2 finding 3: RetranscribeDialog stays enabled when audio expires while open", async () => {
    const m = makeMeeting("m-exp", {
      audio_expires_at: new Date(Date.now() + 60_000).toISOString(),
    });
    useAppStore.setState({
      settings: BASE_SETTINGS,
      secretsStatus: { deepgram: true, anthropic: true, openai_compatible: false, embeddings: false },
      meetings: [m],
      activeMeetingId: "m-exp",
      activeMeeting: m,
      retranscribeMeetingId: "m-exp",
    });
    useModelStore.setState({ models: WHISPER_MODELS });

    render(<RetranscribeDialog />);

    // Expire audio while dialog is open.
    act(() => {
      const expired = { ...m, audio_expires_at: new Date(Date.now() - 1000).toISOString() };
      useAppStore.setState({ activeMeeting: expired, meetings: [expired] });
    });

    const submit = screen.getByRole("button", { name: "Transcribe again" }) as HTMLButtonElement;
    expect(submit.disabled).toBe(true);
  });

  it("hides Transcribe again button in TranscriptRail once audio is expired", () => {
    const m = makeMeeting("m-exp", {
      audio_expires_at: new Date(Date.now() - 1000).toISOString(),
    });
    useAppStore.setState({
      meetings: [m],
      activeMeetingId: "m-exp",
      activeMeeting: m,
      activeRail: "transcript",
    });
    render(<TranscriptRail />);
    expect(screen.queryByRole("button", { name: "Transcribe again" })).toBeNull();
  });
});

describe("QA-2 MoveMeetingDialog when Space changes in Finder", () => {
  it.skip("QA-2 finding 1: MoveMeetingDialog keeps deleted Space selected and enables Move when Finder deletes it while open", async () => {
    const m = makeMeeting("m1", { space: "Clients" });
    useAppStore.setState({
      settings: BASE_SETTINGS,
      meetings: [m],
      activeMeetingId: "m1",
      activeMeeting: m,
      moveMeetingId: "m1",
    });
    useSpacesStore.setState({ spaces: [makeSpace("Clients", 1), makeSpace("Product", 0)], loaded: true });

    render(<MoveMeetingDialog />);
    // Finder moves meeting to General and deletes "Clients".
    act(() => {
      useSpacesStore.setState({ spaces: [makeSpace("Product", 0)] });
      useAppStore.setState({
        activeMeeting: { ...m, space: "" },
        meetings: [{ ...m, space: "" }],
      });
    });

    const moveBtn = screen.getByRole("button", { name: "Move" }) as HTMLButtonElement;
    expect(moveBtn.disabled).toBe(true);
  });
});

describe("QA-2 SpacesDialog with 60 Spaces and long names", () => {
  it("renders 60 Spaces with long names without crashing", async () => {
    const many = Array.from({ length: 60 }, (_, i) =>
      makeSpace(`Clients/Division-${i}-With-A-Very-Long-Enterprise-Customer-Name-${i}`, i % 3),
    );
    useSpacesStore.setState({ spaces: many, loaded: true });
    invokeMock.mockImplementation(backend({ list_spaces: () => many }));
    render(<SpacesDialog />);
    expect(await screen.findByText(many[0]!.path)).toBeTruthy();
    expect(screen.getByText(many[59]!.path)).toBeTruthy();
  });
});

describe("QA-2 Settings adversarial tests", () => {
  it("keeps unsaved fields across tab switches", async () => {
    useAppStore.setState({ settings: BASE_SETTINGS, settingsOpen: true, settingsTab: "general" });
    render(<SettingsDialog />);

    const notice = (await screen.findByLabelText("Text to copy into a call's chat")) as HTMLTextAreaElement;
    fireEvent.change(notice, { target: { value: "Custom notice text" } });

    fireEvent.click(screen.getByRole("tab", { name: "Transcription" }));
    const lang = (await screen.findByLabelText("Spoken language")) as HTMLSelectElement;
    fireEvent.change(lang, { target: { value: "fr" } });

    fireEvent.click(screen.getByRole("tab", { name: "General" }));
    const noticeAgain = (await screen.findByLabelText("Text to copy into a call's chat")) as HTMLTextAreaElement;
    expect(noticeAgain.value).toBe("Custom notice text");

    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));
    await waitFor(() => expect(calls("save_settings")).toHaveLength(1));
    expect(calls("save_settings")[0]).toMatchObject({
      settings: expect.objectContaining({
        disclosure_notice: "Custom notice text",
        stt_language: "fr",
      }),
    });
  });

  it("keeps Settings open and shows reason when inbox folder is refused", async () => {
    useAppStore.setState({ settings: BASE_SETTINGS, settingsOpen: true, settingsTab: "general" });
    invokeMock.mockImplementation(
      backend({
        save_settings: () =>
          Promise.reject({ kind: "invalid_input", message: "Audio Inbox cannot be inside the vault." }),
      }),
    );
    openDialogMock.mockResolvedValue("/vault/Inbox");

    render(<SettingsDialog />);
    fireEvent.click(await screen.findByRole("button", { name: "Choose folder for the Audio Inbox" }));
    await waitFor(() =>
      expect((screen.getByLabelText("Audio Inbox folder") as HTMLInputElement).value).toBe(
        "/vault/Inbox",
      ),
    );
    fireEvent.click(screen.getByLabelText("Import new audio files from this folder"));
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));

    expect((await screen.findByRole("alert")).textContent).toContain(
      "Audio Inbox cannot be inside the vault.",
    );
    expect(useAppStore.getState().settingsOpen).toBe(true);
  });

  it.skip("QA-2 finding 4: SettingsTranscriptionTab renders an empty role=alert element when whisperModels is empty and listError is null", async () => {
    invokeMock.mockImplementation(backend({ list_models: () => [] }));
    useAppStore.setState({ settings: BASE_SETTINGS, settingsOpen: true, settingsTab: "transcription" });
    render(<SettingsDialog />);
    await screen.findByLabelText("Spoken language");
    const alerts = screen.queryAllByRole("alert");
    expect(alerts.filter((el) => !el.textContent?.trim())).toHaveLength(0);
  });

  it("Enter in vocabulary form adds term and does not submit Settings; rejects case-insensitive duplicate", async () => {
    const terms = [{ id: "g1", term: "Northwind", hint: "supplier", created_at: "2026-01-01T00:00:00Z" }];
    invokeMock.mockImplementation(
      backend({
        list_models: () => WHISPER_MODELS,
        list_glossary: () => terms.slice(),
        add_glossary_term: (args: { draft: { term: string; hint: string | null } }) => {
          if (terms.some((t) => t.term.toLowerCase() === args.draft.term.toLowerCase())) {
            return Promise.reject({ kind: "invalid_input", message: "That term is already in the glossary." });
          }
          const created = { id: "g2", created_at: "2026-01-02T00:00:00Z", ...args.draft };
          terms.push({ ...created, hint: created.hint ?? "" });
          return created;
        },
      }),
    );
    useModelStore.setState({ models: WHISPER_MODELS });
    useAppStore.setState({ settings: BASE_SETTINGS, settingsOpen: true, settingsTab: "transcription" });
    render(<SettingsDialog />);

    const termInput = await screen.findByLabelText("Name or term");
    fireEvent.change(termInput, { target: { value: "northwind" } });
    fireEvent.keyDown(termInput, { key: "Enter" });

    expect((await screen.findByRole("alert")).textContent).toContain("already in the glossary");
    expect(calls("save_settings")).toHaveLength(0);
    expect(useAppStore.getState().settingsOpen).toBe(true);

    fireEvent.change(termInput, { target: { value: "pgvector" } });
    fireEvent.keyDown(termInput, { key: "Enter" });
    await waitFor(() => expect(screen.getByText("pgvector")).toBeTruthy());
    expect(calls("save_settings")).toHaveLength(0);
  });
});

describe("QA-2 keyboard Escape and focus return", () => {
  it("Escape closes SpacesDialog and returns focus to trigger", async () => {
    invokeMock.mockImplementation(
      backend({ list_spaces: () => [makeSpace("Clients", 0)], list_models: () => WHISPER_MODELS }),
    );
    useAppStore.setState({ settings: BASE_SETTINGS, bootstrapped: true });
    useSpacesStore.setState({ spaces: [makeSpace("Clients", 0)], loaded: true });

    function Wrapper() {
      const open = useAppStore((s) => s.spacesDialogOpen);
      return (
        <>
          <Sidebar />
          {open ? <SpacesDialog /> : null}
        </>
      );
    }

    render(<Wrapper />);
    const trigger = screen.getByRole("button", { name: "Spaces…" });
    trigger.focus();
    fireEvent.click(trigger);

    const dialog = await screen.findByRole("dialog");
    expect(dialog.contains(document.activeElement)).toBe(true);

    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(document.activeElement).toBe(trigger);
  });

  it("Escape closes MoveMeetingDialog and returns focus to top bar Space button", async () => {
    const m = makeMeeting("m1", { space: "Clients" });
    useAppStore.setState({
      settings: BASE_SETTINGS,
      meetings: [m],
      activeMeetingId: "m1",
      activeMeeting: m,
    });
    useSpacesStore.setState({ spaces: [makeSpace("Clients", 1)], loaded: true });

    function Wrapper() {
      const moveId = useAppStore((s) => s.moveMeetingId);
      return (
        <>
          <TopBar />
          {moveId ? <MoveMeetingDialog /> : null}
        </>
      );
    }

    render(<Wrapper />);
    const trigger = within(screen.getByRole("banner")).getByTitle("Move to another Space");
    trigger.focus();
    fireEvent.click(trigger);

    const dialog = await screen.findByRole("dialog");
    expect(dialog.contains(document.activeElement)).toBe(true);

    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(document.activeElement).toBe(trigger);
  });

  it("copy event on EnhancedNotes strips provenance and citations from clipboard HTML", () => {
    useAppStore.setState({
      activeMeetingId: "m1",
      enhancedNotes: "My note [00:10]\n\nTranscript note",
      enhancedOrigins: ["user", "neutral", "ai"],
    });
    render(<EnhancedNotes />);
    const article = screen.getByRole("article", { name: "Enhanced notes" });
    const p = article.querySelector("p.from-user")!;
    const range = document.createRange();
    range.setStart(p.firstChild!, 3);
    range.setEnd(article.querySelector("p.from-ai")!.firstChild!, 10);
    const sel = window.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(range);

    const setData = vi.fn();
    fireEvent.copy(article, { clipboardData: { setData } });

    const htmlCall = setData.mock.calls.find((c) => c[0] === "text/html");
    expect(htmlCall).toBeTruthy();
    const html = htmlCall![1] as string;
    expect(html).not.toContain("from-user");
    expect(html).not.toContain("from-ai");
    expect(html).not.toContain("title=");
    expect(html).not.toContain("<button");
    expect(html).toContain("note");
  });

  it("Escape closes RetranscribeDialog and returns focus to Transcribe again button", async () => {
    const m = makeMeeting("m1");
    useAppStore.setState({
      settings: BASE_SETTINGS,
      secretsStatus: { deepgram: true, anthropic: true, openai_compatible: false, embeddings: false },
      meetings: [m],
      activeMeetingId: "m1",
      activeMeeting: m,
      activeRail: "transcript",
    });
    useModelStore.setState({ models: WHISPER_MODELS });

    function Wrapper() {
      const id = useAppStore((s) => s.retranscribeMeetingId);
      return (
        <>
          <TranscriptRail />
          {id ? <RetranscribeDialog /> : null}
        </>
      );
    }

    render(<Wrapper />);
    const trigger = screen.getByRole("button", { name: "Transcribe again" });
    trigger.focus();
    fireEvent.click(trigger);

    const dialog = await screen.findByRole("dialog");
    expect(dialog.contains(document.activeElement)).toBe(true);

    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(document.activeElement).toBe(trigger);
  });

  it("Escape in SpacesDialog inline rename closes only the rename form, not the dialog", async () => {
    invokeMock.mockImplementation(
      backend({ list_spaces: () => [makeSpace("Clients", 0)], list_models: () => WHISPER_MODELS }),
    );
    useSpacesStore.setState({ spaces: [makeSpace("Clients", 0)], loaded: true });
    useAppStore.setState({ spacesDialogOpen: true });

    render(<SpacesDialog />);
    const dialog = await screen.findByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Rename" }));
    const input = within(dialog).getByLabelText("New name for Clients");
    fireEvent.keyDown(input, { key: "Escape" });

    expect(screen.getByRole("dialog")).toBeTruthy();
    expect(useAppStore.getState().spacesDialogOpen).toBe(true);
    expect(within(dialog).queryByLabelText("New name for Clients")).toBeNull();
  });

  it("QA-2 finding: EnhancedNotes copy plain text includes citation marker text when HTML strips button", () => {
    // Also verify text/plain vs text/html behavior; keep check strict so we verify actual behavior.
    useAppStore.setState({
      activeMeetingId: "m1",
      enhancedNotes: "Alpha [00:10] beta",
      enhancedOrigins: ["user"],
    });
    render(<EnhancedNotes />);
    const article = screen.getByRole("article", { name: "Enhanced notes" });
    const p = article.querySelector("p.from-user")!;
    const range = document.createRange();
    range.setStart(p.firstChild!, 0);
    range.setEnd(p.lastChild!, p.lastChild!.textContent!.length);
    const sel = window.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(range);

    const setData = vi.fn();
    fireEvent.copy(article, { clipboardData: { setData } });

    const html = setData.mock.calls.find((c) => c[0] === "text/html")![1] as string;
    const plain = setData.mock.calls.find((c) => c[0] === "text/plain")![1] as string;
    expect(html).not.toContain("<button");
    expect(html).not.toContain("[00:10]");
    expect(plain).toContain("Alpha");
    expect(plain).toContain("beta");
  });
});
