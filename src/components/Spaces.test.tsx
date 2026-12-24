import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
const listeners = new Map<string, (event: { payload: unknown }) => void>();
const openFileMock = vi.fn();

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
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: (...args: unknown[]) => openFileMock(...args),
}));

import { useBackendEvents } from "../hooks/useBackendEvents";
import { useAppStore } from "../stores/appStore";
import { useMemoryStore } from "../stores/memoryStore";
import { useRecordingStore } from "../stores/recordingStore";
import { useSpacesStore } from "../stores/spacesStore";
import type { Meeting } from "../types/ipc";
import { MemoryPanel } from "./MemoryPanel";
import { MoveMeetingDialog } from "./MoveMeetingDialog";
import { RecipesTab } from "./RecipesTab";
import { Sidebar } from "./Sidebar";
import { SpacesDialog } from "./SpacesDialog";
import { TopBar } from "./TopBar";
import { BASE_SETTINGS, backend, makeDetail, makeMeeting, makeSpace, type Handlers } from "./testSupport";

const ACME = makeMeeting("acme", { title: "Acme kickoff", space: "Clients/Acme" });
const CLIENTS2 = makeMeeting("c2", { title: "Clients2 review", space: "Clients2" });
const GENERAL = makeMeeting("gen", { title: "Standup", space: "" });
const SPACES = [makeSpace("Clients", 0), makeSpace("Clients/Acme", 1), makeSpace("Clients2", 1)];

function use(handlers: Handlers = {}) {
  invokeMock.mockImplementation(
    backend({
      list_spaces: () => SPACES,
      list_meetings: () => [ACME, CLIENTS2, GENERAL],
      ...handlers,
    }),
  );
}

function calls(command: string): unknown[] {
  return invokeMock.mock.calls.filter((call) => call[0] === command).map((call) => call[1]);
}

function openList(meetings: Meeting[] = [ACME, CLIENTS2, GENERAL]) {
  useAppStore.setState({ settings: BASE_SETTINGS, bootstrapped: true, meetings });
  useSpacesStore.setState({ spaces: SPACES, loaded: true });
}

function sidebarTitles(): string[] {
  const list = screen.getByRole("complementary", { name: "Meetings" }).querySelector("ul");
  if (!list) return [];
  return [...list.querySelectorAll("li > button span.font-medium")].map((el) => el.textContent ?? "");
}

beforeEach(() => {
  invokeMock.mockReset();
  openFileMock.mockReset();
  listeners.clear();
  useAppStore.getState().resetForTests();
  use();
});

afterEach(() => cleanup());

describe("the Space filter", () => {
  it("shows the meetings of a Space and the ones below it, but not a Space with a longer name", () => {
    openList();
    render(<Sidebar />);
    expect(sidebarTitles()).toEqual(["Acme kickoff", "Clients2 review", "Standup"]);

    fireEvent.change(screen.getByLabelText("Space"), { target: { value: "space:Clients" } });
    expect(sidebarTitles()).toEqual(["Acme kickoff"]);

    fireEvent.change(screen.getByLabelText("Space"), { target: { value: "general" } });
    expect(sidebarTitles()).toEqual(["Standup"]);
    expect(useSpacesStore.getState().filter).toBe("");

    fireEvent.change(screen.getByLabelText("Space"), { target: { value: "all" } });
    expect(useSpacesStore.getState().filter).toBeNull();
  });

  it("lists every Space with its number of meetings", () => {
    openList();
    render(<Sidebar />);
    const options = [...(screen.getByLabelText("Space") as HTMLSelectElement).options];
    expect(options.map((o) => o.textContent)).toEqual([
      "All meetings",
      "General",
      "Clients (0)",
      "Clients/Acme (1)",
      "Clients2 (1)",
    ]);
  });

  it("says where new recordings go when the Space is empty", () => {
    openList([GENERAL]);
    useSpacesStore.setState({ filter: "Clients" });
    render(<Sidebar />);
    expect(
      screen.getByText(
        "No meetings in this Space yet. New recordings go here while it is selected.",
      ),
    ).toBeTruthy();
  });

  it("offers only New Space while there is no Space", () => {
    openList([GENERAL]);
    useSpacesStore.setState({ spaces: [] });
    render(<Sidebar />);
    expect(screen.queryByLabelText("Space")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "New Space" }));
    expect(useAppStore.getState().spacesDialogOpen).toBe(true);
  });

  it("searches every meeting, and shows the Space of a hit", async () => {
    openList();
    useSpacesStore.setState({ filter: "" });
    use({
      search_meetings: () => [
        {
          meeting_id: "acme",
          meeting_title: "Acme kickoff",
          created_at: ACME.created_at,
          source: "notes",
          snippet: "budget",
          start_ms: null,
        },
      ],
    });
    render(<Sidebar />);
    fireEvent.change(screen.getByLabelText("Search meetings"), { target: { value: "budget" } });
    expect(await screen.findByText("Clients/Acme ·", { exact: false })).toBeTruthy();
  });

  it("records into the selected Space and says so on Start", async () => {
    useAppStore.setState({ settings: BASE_SETTINGS, bootstrapped: true });
    useSpacesStore.setState({ spaces: SPACES, filter: "Clients/Acme" });
    use({ start_recording: () => makeMeeting("new", { space: "Clients/Acme" }) });
    render(<TopBar />);
    const start = screen.getByRole("button", { name: "Start" });
    expect(start.getAttribute("title")).toBe("Records into Clients/Acme");
    fireEvent.click(start);
    await waitFor(() =>
      expect(calls("start_recording")).toEqual([
        { title: null, eventId: null, space: "Clients/Acme" },
      ]),
    );
  });

  it("imports into the selected Space", async () => {
    useSpacesStore.setState({ spaces: SPACES, filter: "" });
    use({ import_audio: () => makeMeeting("imp") });
    await useAppStore.getState().importAudio("/Users/me/memo.m4a");
    expect(calls("import_audio")).toEqual([{ path: "/Users/me/memo.m4a", space: "" }]);

    useSpacesStore.setState({ filter: null });
    await useAppStore.getState().importAudio("/Users/me/memo2.m4a");
    expect(calls("import_audio")[1]).toEqual({ path: "/Users/me/memo2.m4a", space: null });
  });

  it("goes back to all meetings when a meeting it hides is opened", async () => {
    openList();
    useSpacesStore.setState({ filter: "Clients2" });
    use({ get_meeting: () => makeDetail(ACME) });
    await useAppStore.getState().selectMeeting("acme");
    expect(useAppStore.getState().activeMeetingId).toBe("acme");
    expect(useSpacesStore.getState().filter).toBeNull();
  });

  it("keeps the filter when the opened meeting is in it", async () => {
    openList();
    useSpacesStore.setState({ filter: "Clients" });
    use({ get_meeting: () => makeDetail(ACME) });
    await useAppStore.getState().selectMeeting("acme");
    expect(useSpacesStore.getState().filter).toBe("Clients");
  });

  it("goes back to all meetings for a recording started from the menu bar in another Space", async () => {
    openList();
    useSpacesStore.setState({ filter: "Clients2" });
    use({ get_meeting: () => makeDetail(GENERAL) });
    await useAppStore.getState().handleOutsideRecording({
      meeting: makeMeeting("menu", { space: "" }),
      recording: true,
      error: null,
    });
    expect(useAppStore.getState().activeMeetingId).toBe("menu");
    expect(useSpacesStore.getState().filter).toBeNull();
  });

  it("goes back to all meetings when the filtered Space is gone", async () => {
    useSpacesStore.setState({ spaces: SPACES, filter: "Clients2" });
    use({ list_spaces: () => [makeSpace("Clients", 0)] });
    await useSpacesStore.getState().load();
    expect(useSpacesStore.getState().filter).toBeNull();
  });

  it("carries the filter and Ask Memory's Space through a rename, even when spaces-changed comes first", async () => {
    useSpacesStore.setState({ spaces: SPACES, loaded: true, filter: "Clients/Acme" });
    useMemoryStore.getState().setAskSpace("Clients");
    const after = [makeSpace("Customers"), makeSpace("Customers/Acme", 1), makeSpace("Clients2", 1)];
    use({
      rename_space: async () => {
        // The watcher reports the new folders before the command has answered.
        await useSpacesStore.getState().load();
        return makeSpace("Customers");
      },
      list_spaces: () => (calls("rename_space").length > 0 ? after : SPACES),
    });
    expect(await useSpacesStore.getState().rename("Clients", "Customers")).toBe(true);
    expect(useSpacesStore.getState().filter).toBe("Customers/Acme");
    expect(useMemoryStore.getState().askSpace).toBe("Customers");
  });

  it("follows spaces-changed: reloads the Spaces and the meetings, and moves only the open meeting's Space", async () => {
    const { unmount } = render(<SpacesEventsHarness />);
    useAppStore.setState({
      settings: BASE_SETTINGS,
      activeMeetingId: "acme",
      activeMeeting: ACME,
      rawNotes: "typed",
      isDirty: true,
      notesVersion: 3,
    });
    const renamed = { ...ACME, space: "Customers/Acme", vault_path: "/vault/Customers/Acme/acme.md" };
    use({
      list_spaces: () => [makeSpace("Customers"), makeSpace("Customers/Acme", 1)],
      list_meetings: () => [renamed, GENERAL],
    });
    act(() => listeners.get("spaces-changed")!({ payload: null }));
    await waitFor(() => expect(useAppStore.getState().activeMeeting?.space).toBe("Customers/Acme"));
    const state = useAppStore.getState();
    expect(state.activeMeeting).toEqual({ ...ACME, space: "Customers/Acme" });
    expect(state.rawNotes).toBe("typed");
    expect(state.isDirty).toBe(true);
    expect(useSpacesStore.getState().spaces.map((s) => s.path)).toEqual([
      "Customers",
      "Customers/Acme",
    ]);
    unmount();
  });
});

function SpacesEventsHarness() {
  useBackendEvents(() => {});
  return null;
}

describe("the Spaces dialog", () => {
  beforeEach(() => {
    useSpacesStore.setState({ spaces: SPACES, loaded: true });
  });

  it("creates a Space and lists it", async () => {
    use({
      create_space: ({ path }: { path: string }) => makeSpace(path),
      list_spaces: () =>
        calls("create_space").length > 0 ? [...SPACES, makeSpace("Partners")] : SPACES,
    });
    render(<SpacesDialog />);
    const field = screen.getByPlaceholderText("Clients/Acme");
    fireEvent.change(field, { target: { value: " Partners " } });
    fireEvent.click(screen.getByRole("button", { name: "Create" }));
    await waitFor(() => expect(calls("create_space")).toEqual([{ path: "Partners" }]));
    expect(await screen.findByText("Partners")).toBeTruthy();
    expect((field as HTMLInputElement).value).toBe("");
  });

  it("shows why a Space could not be created", async () => {
    use({
      create_space: () => {
        throw { kind: "invalid_input", message: "A Space with this name exists." };
      },
    });
    render(<SpacesDialog />);
    fireEvent.change(screen.getByPlaceholderText("Clients/Acme"), { target: { value: "Clients" } });
    fireEvent.click(screen.getByRole("button", { name: "Create" }));
    expect((await screen.findByRole("alert")).textContent).toContain(
      "A Space with this name exists.",
    );
  });

  it("renames in place: Enter saves, Escape cancels", async () => {
    use({ rename_space: () => makeSpace("Clients2b", 1) });
    render(<SpacesDialog />);
    const row = screen.getByText("Clients2").closest("li")!;
    fireEvent.click(within(row).getByRole("button", { name: "Rename" }));
    const input = within(row).getByLabelText("New name for Clients2");
    fireEvent.keyDown(input, { key: "Escape" });
    expect(within(row).queryByLabelText("New name for Clients2")).toBeNull();
    expect(calls("rename_space")).toEqual([]);

    fireEvent.click(within(row).getByRole("button", { name: "Rename" }));
    const again = within(row).getByLabelText("New name for Clients2");
    fireEvent.change(again, { target: { value: "Clients2b" } });
    fireEvent.keyDown(again, { key: "Enter" });
    await waitFor(() =>
      expect(calls("rename_space")).toEqual([{ path: "Clients2", name: "Clients2b" }]),
    );
  });

  it("offers Delete only for an empty Space, and confirms first", async () => {
    use({
      delete_space: () => undefined,
      list_spaces: () => [...SPACES, makeSpace("Old", 0)],
    });
    render(<SpacesDialog />);
    const acme = (await screen.findByText("Clients/Acme")).closest("li")!;
    expect(within(acme).queryByRole("button", { name: "Delete" })).toBeNull();
    // "Clients" holds Clients/Acme, so it is not empty either.
    const clients = screen.getByText("Clients", { selector: "p" }).closest("li")!;
    expect(within(clients).queryByRole("button", { name: "Delete" })).toBeNull();

    const old = (await screen.findByText("Old")).closest("li")!;
    fireEvent.click(within(old).getByRole("button", { name: "Delete" }));
    const dialog = useAppStore.getState().confirmDialog!;
    expect(dialog.body).toBe("Deletes the empty folder. A folder that holds other files is kept.");
    expect(calls("delete_space")).toEqual([]);
    await dialog.onConfirm();
    expect(calls("delete_space")).toEqual([{ path: "Old" }]);
  });

  it("sets the recipe a Space starts with", async () => {
    use({
      list_recipes: () => [
        { id: "builtin:summary", name: "Summary", instructions: "", output_format: "markdown", built_in: true },
      ],
      set_space_default_recipe: () => makeSpace("Clients2", 1, "builtin:summary"),
    });
    render(<SpacesDialog />);
    const row = screen.getByText("Clients2").closest("li")!;
    const select = within(row).getByLabelText("Recipe to start with");
    await within(row).findByRole("option", { name: "Summary" });
    fireEvent.change(select, { target: { value: "builtin:summary" } });
    await waitFor(() =>
      expect(calls("set_space_default_recipe")).toEqual([
        { path: "Clients2", recipeId: "builtin:summary" },
      ]),
    );
    fireEvent.change(select, { target: { value: "" } });
    await waitFor(() =>
      expect(calls("set_space_default_recipe")[1]).toEqual({ path: "Clients2", recipeId: null }),
    );
  });
});

describe("moving a meeting", () => {
  function openAcme(overrides: Record<string, unknown> = {}) {
    useAppStore.setState({
      settings: BASE_SETTINGS,
      meetings: [ACME, GENERAL],
      activeMeetingId: "acme",
      activeMeeting: ACME,
      rawNotes: "saved",
      savedRawNotes: "saved",
      moveMeetingId: "acme",
      ...overrides,
    });
    useSpacesStore.setState({ spaces: SPACES, loaded: true });
  }

  it("saves unsaved notes first, then moves, and updates the list and the open meeting", async () => {
    openAcme({ rawNotes: "typed", isDirty: true, notesVersion: 1 });
    const moved = { ...ACME, space: "Clients2", vault_path: "/vault/Clients2/acme.md" };
    use({ move_meeting: () => moved });
    render(<MoveMeetingDialog />);
    expect((screen.getByLabelText("Clients/Acme") as HTMLInputElement).checked).toBe(true);
    fireEvent.click(screen.getByLabelText("Clients2"));
    fireEvent.click(screen.getByRole("button", { name: "Move" }));
    await waitFor(() => expect(useAppStore.getState().moveMeetingId).toBeNull());

    const commands = invokeMock.mock.calls.map((call) => call[0]);
    expect(commands.indexOf("save_raw_notes")).toBeLessThan(commands.indexOf("move_meeting"));
    expect(calls("move_meeting")).toEqual([{ id: "acme", space: "Clients2" }]);
    const state = useAppStore.getState();
    expect(state.activeMeeting).toEqual(moved);
    expect(state.meetings.find((m) => m.id === "acme")).toEqual(moved);
    expect(state.rawNotes).toBe("typed");
    expect(state.liveAnnouncement).toBe("Moved to Clients2");
  });

  it("does not move when the notes cannot be saved, and says so", async () => {
    openAcme({ rawNotes: "typed", isDirty: true, notesVersion: 1 });
    use({
      save_raw_notes: () => {
        throw { kind: "storage", message: "The disk is full." };
      },
    });
    render(<MoveMeetingDialog />);
    fireEvent.click(screen.getByLabelText("General"));
    fireEvent.click(screen.getByRole("button", { name: "Move" }));
    expect((await screen.findByRole("alert")).textContent).toContain("The disk is full.");
    expect(calls("move_meeting")).toEqual([]);
    expect(useAppStore.getState().moveMeetingId).toBe("acme");
    expect(useAppStore.getState().rawNotes).toBe("typed");
  });

  it("keeps the dialog open with the error when the move fails", async () => {
    openAcme();
    use({
      move_meeting: () => {
        throw { kind: "storage", message: "A file with this name is in the way." };
      },
    });
    render(<MoveMeetingDialog />);
    fireEvent.click(screen.getByLabelText("General"));
    fireEvent.click(screen.getByRole("button", { name: "Move" }));
    expect((await screen.findByRole("alert")).textContent).toContain("in the way");
    expect(screen.getByRole("dialog")).toBeTruthy();
    expect(useAppStore.getState().activeMeeting).toEqual(ACME);
  });

  it("creates a new Space and moves into it", async () => {
    openAcme();
    const moved = { ...ACME, space: "Partners/Beta" };
    use({
      create_space: () => makeSpace("Partners/Beta"),
      move_meeting: () => moved,
    });
    render(<MoveMeetingDialog />);
    fireEvent.change(screen.getByLabelText("New Space path"), {
      target: { value: "Partners/Beta" },
    });
    expect((screen.getByLabelText("New Space") as HTMLInputElement).checked).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Move" }));
    await waitFor(() =>
      expect(calls("move_meeting")).toEqual([{ id: "acme", space: "Partners/Beta" }]),
    );
    expect(calls("create_space")).toEqual([{ path: "Partners/Beta" }]);
  });

  it("is refused while that meeting records", async () => {
    openAcme();
    useRecordingStore.getState().applyRecordingState({ meeting_id: "acme", elapsed_ms: 1000 });
    render(<MoveMeetingDialog />);
    const move = screen.getByRole("button", { name: "Move" }) as HTMLButtonElement;
    expect(move.disabled).toBe(true);
    expect(move.title).toBe("Stop the recording to move this meeting.");
    expect(await useSpacesStore.getState().move("acme", "")).toBe(
      "Stop the recording to move this meeting.",
    );
    expect(calls("move_meeting")).toEqual([]);
  });

  it("is offered on the sidebar row and in the top bar, and not while recording", () => {
    openAcme({ moveMeetingId: null });
    render(
      <>
        <Sidebar />
        <TopBar />
      </>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Move Acme kickoff" }));
    expect(useAppStore.getState().moveMeetingId).toBe("acme");

    useAppStore.setState({ moveMeetingId: null });
    const spaceButton = within(screen.getByRole("banner")).getByTitle("Move to another Space");
    expect(spaceButton.textContent).toBe("Clients/Acme");
    fireEvent.click(spaceButton);
    expect(useAppStore.getState().moveMeetingId).toBe("acme");

    act(() =>
      useRecordingStore.getState().applyRecordingState({ meeting_id: "acme", elapsed_ms: 0 }),
    );
    expect(
      (screen.getByRole("button", { name: "Move Acme kickoff" }) as HTMLButtonElement).disabled,
    ).toBe(true);
  });
});

describe("Recipes and Ask Memory in a Space", () => {
  const RECIPES = [
    { id: "builtin:summary", name: "Summary", instructions: "", output_format: "markdown", built_in: true },
    { id: "r-acme", name: "Acme report", instructions: "x", output_format: "markdown", built_in: false },
  ];

  it("preselects the Space's recipe, and keeps the person's choice until another meeting opens", async () => {
    use({ list_recipes: () => RECIPES });
    useSpacesStore.setState({
      spaces: [makeSpace("Clients/Acme", 1, "r-acme")],
      loaded: true,
    });
    useAppStore.setState({ activeMeetingId: "acme", activeMeeting: ACME });
    const { unmount } = render(<RecipesTab />);
    const select = (await screen.findByLabelText("Recipe")) as HTMLSelectElement;
    await waitFor(() => expect(select.value).toBe("r-acme"));
    fireEvent.change(select, { target: { value: "builtin:summary" } });
    unmount();

    render(<RecipesTab />);
    const again = (await screen.findByLabelText("Recipe")) as HTMLSelectElement;
    await waitFor(() => expect(again.value).toBe("builtin:summary"));

    act(() => useAppStore.setState({ activeMeetingId: "gen", activeMeeting: GENERAL }));
    act(() => useAppStore.setState({ activeMeetingId: "acme", activeMeeting: ACME }));
    await waitFor(() => expect(again.value).toBe("r-acme"));
  });

  it("asks in a Space, carries only that Space's turns, and Send once repeats both", async () => {
    const answer = { text: "Yes.", citations: [], grounded: true, mode: "hybrid" };
    let blockNext = false;
    use({
      ask_memory: (args: { allowCloud: boolean }) => {
        if (blockNext && !args.allowCloud) throw { kind: "cloud_blocked", message: "Local-Only" };
        return answer;
      },
    });
    useAppStore.setState({ settings: BASE_SETTINGS, activeRail: "memory" });
    useSpacesStore.setState({ spaces: SPACES, loaded: true });
    render(<MemoryPanel />);

    await useMemoryStore.getState().ask("All of them?");
    fireEvent.change(screen.getByLabelText("Ask in"), { target: { value: "space:Clients" } });
    expect(useMemoryStore.getState().askSpace).toBe("Clients");
    await act(() => useMemoryStore.getState().ask("Clients only?"));
    expect(screen.getByText("In Clients")).toBeTruthy();

    blockNext = true;
    await act(() => useMemoryStore.getState().ask("Clients again?"));
    const asks = calls("ask_memory") as Array<Record<string, unknown>>;
    expect(asks[0]).toMatchObject({ question: "All of them?", history: [], space: null });
    expect(asks[1]).toMatchObject({ question: "Clients only?", history: [], space: "Clients" });
    const blocked = asks[2]!;
    expect(blocked).toMatchObject({
      question: "Clients again?",
      history: [{ question: "Clients only?", answer: "Yes." }],
      space: "Clients",
      allowCloud: false,
    });

    // The person changes the Space before allowing the request: it still goes where it was asked.
    useMemoryStore.getState().setAskSpace(null);
    await act(() => useAppStore.getState().confirmDialog!.onConfirm());
    await waitFor(() => expect(calls("ask_memory")).toHaveLength(4));
    expect(calls("ask_memory")[3]).toEqual({ ...blocked, allowCloud: true });
  });
});
