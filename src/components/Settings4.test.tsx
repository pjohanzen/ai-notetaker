import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
const openMock = vi.fn();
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
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: (...args: unknown[]) => openMock(...args) }));

import { useBackendEvents } from "../hooks/useBackendEvents";
import { useAppStore } from "../stores/appStore";
import { useInboxStore } from "../stores/inboxStore";
import { useSpacesStore } from "../stores/spacesStore";
import {
  GLOSSARY_HINT_MAX_CHARS,
  GLOSSARY_MAX_TERMS,
  GLOSSARY_TERM_MAX_CHARS,
  type GlossaryTerm,
  type InboxStatus,
  type Settings,
} from "../types/ipc";
import { InlineStatusBar } from "./InlineStatusBar";
import { SettingsDialog } from "./SettingsDialog";
import { BASE_SETTINGS, backend, makeMeeting, makeSpace, type Handlers } from "./testSupport";

function term(id: string, text: string, hint: string | null = null): GlossaryTerm {
  return { id, term: text, hint, created_at: "2026-12-01T00:00:00Z" };
}

const INBOX_OFF: InboxStatus = { state: "off", waiting: 0, existing: 0, message: null, recent: [] };

function use(handlers: Handlers = {}) {
  invokeMock.mockImplementation(
    backend({
      save_settings: ({ settings }: { settings: Settings }) => settings,
      ...handlers,
    }),
  );
}

function savedSettings(): Settings {
  const call = invokeMock.mock.calls.find((c) => c[0] === "save_settings");
  return (call![1] as { settings: Settings }).settings;
}

function calls(command: string): unknown[] {
  return invokeMock.mock.calls.filter((call) => call[0] === command).map((call) => call[1]);
}

async function openTab(name: string) {
  render(<SettingsDialog />);
  fireEvent.click(screen.getByRole("tab", { name }));
}

beforeEach(() => {
  invokeMock.mockReset();
  openMock.mockReset();
  listeners.clear();
  useAppStore.getState().resetForTests();
  useAppStore.setState({ settings: BASE_SETTINGS, bootstrapped: true, settingsOpen: true });
  useSpacesStore.setState({ spaces: [makeSpace("Clients"), makeSpace("Clients/Acme")] });
  use();
});

afterEach(() => cleanup());

describe("Settings → Transcription", () => {
  it("saves the spoken language and speaker-bleed suppression with the form", async () => {
    await openTab("Transcription");
    const language = (await screen.findByLabelText("Spoken language")) as HTMLSelectElement;
    expect(language.value).toBe("");
    expect([...language.options].slice(0, 3).map((o) => o.textContent)).toEqual([
      "Detect automatically",
      "English",
      "Spanish",
    ]);
    fireEvent.change(language, { target: { value: "de" } });
    fireEvent.click(screen.getByLabelText("Speaker-bleed suppression (no headphones)"));
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));
    await waitFor(() => expect(calls("save_settings")).toHaveLength(1));
    expect(savedSettings()).toEqual({ ...BASE_SETTINGS, stt_language: "de", echo_suppression: true });
  });

  it("goes back to detecting the language", async () => {
    useAppStore.setState({ settings: { ...BASE_SETTINGS, stt_language: "fr" } });
    await openTab("Transcription");
    const language = (await screen.findByLabelText("Spoken language")) as HTMLSelectElement;
    expect(language.value).toBe("fr");
    fireEvent.change(language, { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));
    await waitFor(() => expect(savedSettings().stt_language).toBeNull());
  });
});

describe("Personal vocabulary", () => {
  it("adds a term with Enter, without saving the settings", async () => {
    let nextId = 2;
    use({
      list_glossary: () => [term("g1", "Kubernetes")],
      add_glossary_term: ({ draft }: { draft: { term: string; hint: string | null } }) =>
        term(`g${nextId++}`, draft.term, draft.hint),
    });
    await openTab("Transcription");
    await screen.findByText("Kubernetes");
    const termField = screen.getByLabelText("Name or term") as HTMLInputElement;
    const hintField = screen.getByLabelText(
      "What it means or how it sounds (optional)",
    ) as HTMLInputElement;
    expect(termField.maxLength).toBe(GLOSSARY_TERM_MAX_CHARS);
    expect(hintField.maxLength).toBe(GLOSSARY_HINT_MAX_CHARS);

    fireEvent.change(termField, { target: { value: " Siobhán " } });
    fireEvent.change(hintField, { target: { value: "shi-VAWN" } });
    fireEvent.keyDown(hintField, { key: "Enter" });
    await screen.findByText("Siobhán");
    expect(calls("add_glossary_term")).toEqual([{ draft: { term: "Siobhán", hint: "shi-VAWN" } }]);
    expect(calls("save_settings")).toEqual([]);
    expect(useAppStore.getState().settingsOpen).toBe(true);
    expect(termField.value).toBe("");

    fireEvent.change(termField, { target: { value: "Acme" } });
    fireEvent.keyDown(termField, { key: "Enter" });
    await screen.findByText("Acme");
    expect(calls("add_glossary_term")[1]).toEqual({ draft: { term: "Acme", hint: null } });
    expect(calls("save_settings")).toEqual([]);
  });

  it("edits in place and deletes without asking, saying what went", async () => {
    use({
      list_glossary: () => [term("g1", "Kubernetes", "k8s")],
      update_glossary_term: ({ draft }: { draft: { term: string; hint: string | null } }) =>
        term("g1", draft.term, draft.hint),
      delete_glossary_term: () => undefined,
    });
    await openTab("Transcription");
    const row = (await screen.findByText("Kubernetes")).closest("li")!;
    fireEvent.click(within(row).getByRole("button", { name: "Edit" }));
    const edit = within(row).getByLabelText("Term");
    fireEvent.keyDown(edit, { key: "Escape" });
    expect(useAppStore.getState().settingsOpen).toBe(true);
    expect(within(row).queryByLabelText("Term")).toBeNull();

    fireEvent.click(within(row).getByRole("button", { name: "Edit" }));
    fireEvent.change(within(row).getByLabelText("Term"), { target: { value: "K8s" } });
    fireEvent.keyDown(within(row).getByLabelText("Term"), { key: "Enter" });
    await screen.findByText("K8s");
    expect(calls("update_glossary_term")).toEqual([
      { id: "g1", draft: { term: "K8s", hint: "k8s" } },
    ]);
    expect(calls("save_settings")).toEqual([]);

    const updated = screen.getByText("K8s").closest("li")!;
    fireEvent.click(within(updated).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(screen.queryByText("K8s")).toBeNull());
    expect(calls("delete_glossary_term")).toEqual([{ id: "g1" }]);
    expect(useAppStore.getState().confirmDialog).toBeNull();
    expect(useAppStore.getState().liveAnnouncement).toBe("Deleted K8s");
  });

  it("shows why a term was refused", async () => {
    use({
      add_glossary_term: () => {
        throw { kind: "invalid_input", message: "This term is already in the list." };
      },
    });
    await openTab("Transcription");
    const field = await screen.findByLabelText("Name or term");
    fireEvent.change(field, { target: { value: "Acme" } });
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    const message = await screen.findByText("This term is already in the list.");
    expect(message.getAttribute("role")).toBe("alert");
  });

  it("is closed for new terms when the list is full", async () => {
    use({
      list_glossary: () =>
        Array.from({ length: GLOSSARY_MAX_TERMS }, (_, i) => term(`g${i}`, `Term ${i}`)),
    });
    await openTab("Transcription");
    await screen.findByText("Term 0");
    expect((screen.getByLabelText("Name or term") as HTMLInputElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "Add" }) as HTMLButtonElement).disabled).toBe(true);
    expect(
      screen.getByText("The list holds 200 terms at most. Delete one to add another."),
    ).toBeTruthy();
  });
});

describe("Settings → keyboard tabs", () => {
  it("moves selection and focus with ArrowRight, ArrowLeft, Home, and End", () => {
    render(<SettingsDialog />);
    const general = screen.getByRole("tab", { name: "General" });
    const transcription = screen.getByRole("tab", { name: "Transcription" });
    const integrations = screen.getByRole("tab", { name: "Integrations" });

    expect(general.getAttribute("aria-selected")).toBe("true");
    general.focus();

    fireEvent.keyDown(general, { key: "ArrowRight" });
    expect(transcription.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(transcription);

    fireEvent.keyDown(transcription, { key: "End" });
    expect(integrations.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(integrations);

    fireEvent.keyDown(integrations, { key: "Home" });
    expect(general.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(general);

    fireEvent.keyDown(general, { key: "ArrowLeft" });
    expect(integrations.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(integrations);
  });
});

describe("Settings → General", () => {
  it("saves the notice and every inbox field with the form", async () => {
    openMock.mockResolvedValue("/Users/me/Voice Memos");
    await openTab("General");
    const notice = (await screen.findByLabelText(
      "Text to copy into a call's chat",
    )) as HTMLTextAreaElement;
    expect(notice.maxLength).toBe(500);
    expect(notice.rows).toBe(3);
    fireEvent.change(notice, { target: { value: "  Recording for notes.  " } });

    const enable = screen.getByLabelText(
      "Import new audio files from this folder",
    ) as HTMLInputElement;
    expect(enable.disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Choose folder for the Audio Inbox" }));
    await waitFor(() => expect(enable.disabled).toBe(false));
    expect((screen.getByLabelText("Audio Inbox folder") as HTMLInputElement).value).toBe(
      "/Users/me/Voice Memos",
    );
    fireEvent.click(enable);
    fireEvent.change(screen.getByLabelText("Put them in"), {
      target: { value: "space:Clients/Acme" },
    });
    fireEvent.click(screen.getByLabelText("Make these meetings Local-Only"));
    fireEvent.click(screen.getByLabelText("Move it to an Imported folder beside it"));

    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));
    await waitFor(() => expect(calls("save_settings")).toHaveLength(1));
    expect(savedSettings()).toEqual({
      ...BASE_SETTINGS,
      disclosure_notice: "Recording for notes.",
      inbox_enabled: true,
      inbox_path: "/Users/me/Voice Memos",
      inbox_space: "Clients/Acme",
      inbox_local_only: true,
      inbox_after_import: "move_to_imported",
    });
  });

  it("puts inbox meetings in General with an empty path", async () => {
    useAppStore.setState({
      settings: { ...BASE_SETTINGS, inbox_path: "/in", inbox_space: "Clients" },
    });
    await openTab("General");
    fireEvent.change(await screen.findByLabelText("Put them in"), { target: { value: "general" } });
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));
    await waitFor(() => expect(savedSettings().inbox_space).toBe(""));
  });

  it("shows the live inbox state only while the saved setting is on, and imports existing files", async () => {
    const status: InboxStatus = {
      state: "waiting",
      waiting: 2,
      existing: 3,
      message: "Add a Deepgram key in Settings.",
      recent: [
        {
          file_name: "memo.m4a",
          meeting_id: null,
          state: "failed",
          error: "Not an audio file.",
          created_at: "2026-12-24T10:00:00Z",
        },
      ],
    };
    use({
      inbox_status: () => status,
      import_existing_inbox_files: () => ({ ...status, existing: 0, state: "importing" }),
    });
    useAppStore.setState({
      settings: { ...BASE_SETTINGS, inbox_enabled: true, inbox_path: "/in" },
    });
    await openTab("General");
    expect(
      await screen.findByText("2 files are waiting: Add a Deepgram key in Settings."),
    ).toBeTruthy();
    expect(screen.getByText("memo.m4a")).toBeTruthy();
    expect(screen.getByText("Not an audio file.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Import 3 existing files" }));
    await screen.findByText("Importing…");
    expect(screen.queryByRole("button", { name: /existing files?/ })).toBeNull();
  });

  it("says nothing of the inbox's state while it is off", async () => {
    use({ inbox_status: () => ({ ...INBOX_OFF, state: "watching" }) });
    await openTab("General");
    await screen.findByLabelText("Audio Inbox folder");
    expect(screen.queryByText("Watching for new files.")).toBeNull();
  });
});

describe("the inbox outside Settings", () => {
  function Events() {
    useBackendEvents(() => {});
    return null;
  }

  it("lists a meeting from the inbox without opening it", async () => {
    useAppStore.setState({ activeMeetingId: "open", activeMeeting: makeMeeting("open") });
    render(<Events />);
    const added = makeMeeting("inbox", { title: "Voice memo" });
    act(() => listeners.get("meeting-added")!({ payload: added }));
    expect(useAppStore.getState().meetings.map((m) => m.id)).toContain("inbox");
    expect(useAppStore.getState().activeMeetingId).toBe("open");
    expect(calls("get_meeting")).toEqual([]);
  });

  it("shows a failed file once in the status bar, and nothing for normal imports", async () => {
    render(
      <>
        <Events />
        <InlineStatusBar />
      </>,
    );
    act(() =>
      listeners.get("inbox-status")!({
        payload: {
          ...INBOX_OFF,
          state: "importing",
          recent: [
            {
              file_name: "ok.m4a",
              meeting_id: "m1",
              state: "imported",
              error: null,
              created_at: new Date().toISOString(),
            },
          ],
        },
      }),
    );
    expect(screen.queryByText(/ok\.m4a/)).toBeNull();

    // An inbox meeting failing must not also be reported as the window's import.
    act(() =>
      listeners.get("import-progress")!({
        payload: { meeting_id: "m2", stage: "failed", message: "No speech found." },
      }),
    );
    act(() =>
      listeners.get("inbox-status")!({
        payload: {
          ...INBOX_OFF,
          state: "watching",
          recent: [
            {
              file_name: "bad.m4a",
              meeting_id: "m2",
              state: "failed",
              error: "No speech found.",
              created_at: new Date().toISOString(),
            },
          ],
        },
      }),
    );
    expect(screen.getByText("Could not import bad.m4a: No speech found.")).toBeTruthy();
    expect(useAppStore.getState().noticeError).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByText(/bad\.m4a/)).toBeNull();
  });

  it("leaves a failure from before the app started alone", () => {
    render(<InlineStatusBar />);
    act(() =>
      useInboxStore.getState().applyStatus({
        ...INBOX_OFF,
        recent: [
          {
            file_name: "old.m4a",
            meeting_id: null,
            state: "failed",
            error: "Broken.",
            created_at: "2020-01-01T00:00:00Z",
          },
        ],
      }),
    );
    expect(screen.queryByText(/old\.m4a/)).toBeNull();
  });

  it("says when files wait for a key or a model, with Open Settings", () => {
    render(<InlineStatusBar />);
    act(() =>
      useInboxStore.getState().applyStatus({
        ...INBOX_OFF,
        state: "waiting",
        waiting: 1,
        message: "Download a local model in Settings.",
      }),
    );
    const line = screen.getByText("Download a local model in Settings.").closest("div")!;
    fireEvent.click(within(line).getByRole("button", { name: "Open Settings" }));
    expect(useAppStore.getState().settingsTab).toBe("transcription");
  });
});
