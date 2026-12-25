import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

import { useAppStore } from "../stores/appStore";
import { useSpacesStore } from "../stores/spacesStore";
import type {
  Commitment,
  CommitmentHubFilter,
  CommitmentHubItem,
  CommitmentHubPage,
} from "../types/ipc";
import { CommitmentsHub } from "./CommitmentsHub";
import { makeSpace } from "./testSupport";

function makeItem(
  id: string,
  overrides: Partial<CommitmentHubItem> = {},
): CommitmentHubItem {
  return {
    id,
    meeting_id: "m1",
    meeting_title: "Weekly sync",
    meeting_created_at: "2026-01-05T09:00:00Z",
    meeting_space: "",
    meeting_local_only: false,
    meeting_has_audio: true,
    owner: "Ana",
    text: `Commitment ${id}`,
    status: "open",
    due_hint: "Friday",
    timestamp_ms: 15_000,
    created_at: "2026-01-05T09:00:00Z",
    ...overrides,
  };
}

function makePage(
  items: CommitmentHubItem[],
  overrides: Partial<CommitmentHubPage> = {},
): CommitmentHubPage {
  return {
    items,
    total: items.length,
    open_count: items.filter((item) => item.status === "open").length,
    done_count: items.filter((item) => item.status === "done").length,
    owners: [...new Set(items.map((item) => item.owner).filter((owner): owner is string => !!owner))],
    ...overrides,
  };
}

function makeCommitment(
  item: CommitmentHubItem,
  status: "open" | "done",
): Commitment {
  return {
    id: item.id,
    meeting_id: item.meeting_id,
    meeting_title: item.meeting_title,
    owner: item.owner,
    text: item.text,
    status,
    due_hint: item.due_hint,
    timestamp_ms: item.timestamp_ms,
    created_at: item.created_at,
  };
}

beforeEach(() => {
  invokeMock.mockReset();
  useAppStore.getState().resetForTests();
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("CommitmentsHub", () => {
  it("loads the hub with counts, owner options, Local-Only badge and source jump", async () => {
    useSpacesStore.setState({ spaces: [makeSpace("Clients", 2)], loaded: true });
    const open = makeItem("c1", {
      text: "Send recap",
      owner: "Ana",
      meeting_title: "Weekly sync",
      timestamp_ms: 15_000,
      meeting_has_audio: true,
    });
    const local = makeItem("c2", {
      text: "Book venue",
      owner: "Bo",
      meeting_title: "Launch review",
      meeting_space: "Clients",
      meeting_local_only: true,
      meeting_has_audio: false,
      timestamp_ms: null,
      due_hint: null,
      status: "done",
    });
    const page = makePage([open, local], {
      total: 2,
      open_count: 3,
      done_count: 1,
      owners: ["Ana", "Bo"],
    });
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "list_commitments_hub") return page;
      return undefined;
    });

    render(<CommitmentsHub />);

    expect(await screen.findByRole("heading", { name: "Commitments" })).toBeTruthy();
    expect(await screen.findByText("Send recap")).toBeTruthy();
    expect(invokeMock).toHaveBeenCalledWith("list_commitments_hub", {
      filter: { limit: 50, offset: 0, status: "open" },
    });

    expect(screen.getByRole("button", { name: "Open (3)" }).getAttribute("aria-pressed")).toBe(
      "true",
    );
    expect(screen.getByRole("button", { name: "Done (1)" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "All" })).toBeTruthy();

    const spaceSelect = screen.getByLabelText("Space") as HTMLSelectElement;
    expect([...spaceSelect.options].map((option) => option.text)).toEqual([
      "All spaces",
      "Vault root",
      "Clients",
    ]);
    const ownerSelect = screen.getByLabelText("Owner") as HTMLSelectElement;
    expect([...ownerSelect.options].map((option) => option.text)).toEqual([
      "All owners",
      "Ana",
      "Bo",
    ]);

    // Local-Only pill only on that meeting's commitment.
    expect(screen.getAllByText("Local-Only")).toHaveLength(1);

    const audioJump = screen.getByRole("button", { name: "Open Weekly sync [00:15] · audio" });
    expect(audioJump.textContent).toContain("[00:15]");
    expect(audioJump.textContent).toContain("Audio");
    expect(audioJump.getAttribute("title")).toContain("jump to audio");
    const plainJump = screen.getByRole("button", { name: "Open Launch review" });
    expect(plainJump.textContent).not.toContain("[");
    expect(plainJump.textContent).not.toContain("Audio");
    expect(screen.queryByRole("button", { name: "Load more" })).toBeNull();
  });

  it("shows loading, empty, and error states", async () => {
    invokeMock.mockImplementation(
      () => new Promise(() => {}),
    );
    const loadingRender = render(<CommitmentsHub />);
    expect(screen.getByRole("status").textContent).toBe("Loading commitments…");
    loadingRender.unmount();

    invokeMock.mockReset();
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "list_commitments_hub") return makePage([]);
      return undefined;
    });
    const emptyRender = render(<CommitmentsHub />);
    expect(await screen.findByText("No commitments match these filters.")).toBeTruthy();
    emptyRender.unmount();

    invokeMock.mockReset();
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "list_commitments_hub") {
        throw { kind: "storage", message: "Disk unavailable" };
      }
      return undefined;
    });
    render(<CommitmentsHub />);
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toBe("Disk unavailable");
  });

  it("filters by status, Space, Owner, and debounced query", async () => {
    useSpacesStore.setState({ spaces: [makeSpace("Clients", 2)], loaded: true });
    const open = makeItem("c1", { text: "Send recap" });
    const done = makeItem("c2", { text: "Book venue", status: "done" });
    const filters: CommitmentHubFilter[] = [];
    invokeMock.mockImplementation(async (cmd: string, args?: { filter?: CommitmentHubFilter }) => {
      if (cmd === "list_commitments_hub") {
        const filter = args?.filter ?? {};
        filters.push(filter);
        if (filter.status === "done") {
          return makePage([done], { total: 1, open_count: 1, done_count: 1, owners: ["Ana", "Bo"] });
        }
        if (filter.status === undefined) {
          return makePage([open, done], {
            total: 2,
            open_count: 1,
            done_count: 1,
            owners: ["Ana", "Bo"],
          });
        }
        return makePage([open], { total: 1, open_count: 1, done_count: 1, owners: ["Ana", "Bo"] });
      }
      return undefined;
    });

    render(<CommitmentsHub />);
    await screen.findByText("Send recap");
    expect(filters).toHaveLength(1);
    expect(filters[0]).toMatchObject({ status: "open", limit: 50, offset: 0 });

    fireEvent.click(screen.getByRole("button", { name: "Done (1)" }));
    await waitFor(() => expect(filters.at(-1)?.status).toBe("done"));
    expect(await screen.findByText("Book venue")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "All" }));
    await waitFor(() => expect(filters.at(-1)?.status).toBeUndefined());
    expect(filters.at(-1)).not.toHaveProperty("status");

    fireEvent.click(screen.getByRole("button", { name: "Open (1)" }));
    await waitFor(() => expect(filters.at(-1)?.status).toBe("open"));

    fireEvent.change(screen.getByLabelText("Space"), { target: { value: "Clients" } });
    await waitFor(() => expect(filters.at(-1)?.space).toBe("Clients"));
    expect(filters.at(-1)?.status).toBe("open");

    fireEvent.change(screen.getByLabelText("Space"), { target: { value: "" } });
    await waitFor(() => expect(filters.at(-1)?.space).toBe(""));

    fireEvent.change(screen.getByLabelText("Owner"), { target: { value: "Bo" } });
    await waitFor(() => expect(filters.at(-1)?.owner).toBe("Bo"));

    const beforeQuery = filters.length;
    fireEvent.change(screen.getByLabelText("Search commitments"), {
      target: { value: "budget" },
    });
    // Debounced: no extra request on the keystroke itself.
    expect(filters).toHaveLength(beforeQuery);
    await waitFor(() => expect(filters.at(-1)?.query).toBe("budget"));
    expect(filters.at(-1)).toMatchObject({
      status: "open",
      space: "",
      owner: "Bo",
      query: "budget",
      offset: 0,
    });
  });

  it("toggles a commitment open/done immediately and rolls back when saving fails", async () => {
    const item = makeItem("c1", { text: "Send recap", status: "open" });
    let failToggle = true;
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, any>) => {
      if (cmd === "list_commitments_hub") {
        return makePage([item], { total: 1, open_count: 1, done_count: 0, owners: ["Ana"] });
      }
      if (cmd === "set_commitment_status") {
        if (failToggle) throw { kind: "storage", message: "Disk full" };
        return makeCommitment(item, args?.status);
      }
      return undefined;
    });

    render(<CommitmentsHub />);
    const checkbox = (await screen.findByRole("checkbox", {
      name: "Send recap",
    })) as HTMLInputElement;
    expect(checkbox.checked).toBe(false);

    // Failure rolls the optimistic change back.
    fireEvent.click(checkbox);
    expect(checkbox.checked).toBe(true);
    expect(screen.getByRole("button", { name: "Open (0)" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Done (1)" })).toBeTruthy();
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("set_commitment_status", {
        id: "c1",
        status: "done",
      });
    });
    expect((await screen.findByRole("alert")).textContent).toBe("Disk full");
    await waitFor(() => {
      expect(
        (screen.getByRole("checkbox", { name: "Send recap" }) as HTMLInputElement).checked,
      ).toBe(false);
    });
    expect(screen.getByRole("button", { name: "Open (1)" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Done (0)" })).toBeTruthy();

    // Once the backend accepts it, the optimistic state stays.
    failToggle = false;
    fireEvent.click(screen.getByRole("checkbox", { name: "Send recap" }));
    expect(
      (screen.getByRole("checkbox", { name: "Send recap" }) as HTMLInputElement).checked,
    ).toBe(true);
    expect(screen.getByRole("button", { name: "Open (0)" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Done (1)" })).toBeTruthy();
    await waitFor(() => {
      expect(
        (screen.getByRole("checkbox", { name: "Send recap" }) as HTMLInputElement).checked,
      ).toBe(true);
    });
  });

  it("toggles a commitment in place on the All tab", async () => {
    const item = makeItem("c1", { text: "Send recap", status: "open" });
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, any>) => {
      if (cmd === "list_commitments_hub") {
        return makePage([item], { total: 1, open_count: 1, done_count: 0, owners: ["Ana"] });
      }
      if (cmd === "set_commitment_status") {
        return makeCommitment(item, args?.status);
      }
      return undefined;
    });

    render(<CommitmentsHub />);
    await screen.findByText("Send recap");
    fireEvent.click(screen.getByRole("button", { name: "All" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("list_commitments_hub", {
        filter: { limit: 50, offset: 0 },
      }),
    );

    const checkbox = (await screen.findByRole("checkbox", {
      name: "Send recap",
    })) as HTMLInputElement;
    fireEvent.click(checkbox);
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("set_commitment_status", {
        id: "c1",
        status: "done",
      });
    });
    await waitFor(() => {
      expect(
        (screen.getByRole("checkbox", { name: "Send recap" }) as HTMLInputElement).checked,
      ).toBe(true);
    });
    expect(screen.getByRole("button", { name: "Open (0)" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Done (1)" })).toBeTruthy();
  });

  it("edits owner and due hint inline", async () => {
    const item = makeItem("c1", { text: "Send recap", owner: "Ana", due_hint: "Friday" });
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, any>) => {
      if (cmd === "list_commitments_hub") {
        return makePage([item], { total: 1, open_count: 1, done_count: 0, owners: ["Ana"] });
      }
      if (cmd === "update_commitment") {
        const draft = args?.draft as { owner: string | null; due_hint: string | null };
        return {
          ...makeCommitment(item, "open"),
          owner: draft.owner,
          due_hint: draft.due_hint,
        };
      }
      return undefined;
    });

    render(<CommitmentsHub />);
    await screen.findByText("Send recap");
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));

    const ownerInput = screen.getByPlaceholderText("Owner") as HTMLInputElement;
    const dueInput = screen.getByPlaceholderText("Due hint") as HTMLInputElement;
    expect(ownerInput.value).toBe("Ana");
    expect(dueInput.value).toBe("Friday");
    fireEvent.change(ownerInput, { target: { value: "Bo" } });
    fireEvent.change(dueInput, { target: { value: "Next Monday" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("update_commitment", {
        id: "c1",
        draft: {
          text: "Send recap",
          owner: "Bo",
          due_hint: "Next Monday",
          timestamp_ms: 15_000,
        },
      });
    });
    await waitFor(() => {
      expect(screen.getByRole("option", { name: "Bo" })).toBeTruthy();
      expect(screen.getByText("Due: Next Monday")).toBeTruthy();
    });
    expect(screen.queryByPlaceholderText("Owner")).toBeNull();
    expect(screen.queryByPlaceholderText("Due hint")).toBeNull();
  });

  it("deletes a commitment through the backend tombstone", async () => {
    const item = makeItem("c1", { text: "Send recap", status: "open" });
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "list_commitments_hub") {
        return makePage([item], { total: 1, open_count: 1, done_count: 0, owners: ["Ana"] });
      }
      if (cmd === "delete_commitment") return undefined;
      return undefined;
    });

    render(<CommitmentsHub />);
    await screen.findByText("Send recap");
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("delete_commitment", { id: "c1" });
    });
    await waitFor(() => {
      expect(screen.queryByText("Send recap")).toBeNull();
    });
    expect(screen.getByText("No commitments match these filters.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Open (0)" })).toBeTruthy();
  });

  it("opens the meeting with replay lead-in only when audio is available", async () => {
    const originalSelectMeeting = useAppStore.getState().selectMeeting;
    const selectSpy = vi.fn(async () => {});
    useAppStore.setState({ selectMeeting: selectSpy });
    try {
      const items = [
        makeItem("c1", {
          text: "Task one",
          meeting_id: "m1",
          meeting_title: "Weekly sync",
          timestamp_ms: 15_000,
          meeting_has_audio: true,
        }),
        makeItem("c2", {
          text: "Task two",
          meeting_id: "m2",
          meeting_title: "No audio meeting",
          timestamp_ms: 15_000,
          meeting_has_audio: false,
        }),
        makeItem("c3", {
          text: "Task three",
          meeting_id: "m3",
          meeting_title: "Expired audio",
          timestamp_ms: null,
          meeting_has_audio: false,
        }),
        makeItem("c4", {
          text: "Task four",
          meeting_id: "m4",
          meeting_title: "Near start",
          timestamp_ms: 500,
          meeting_has_audio: true,
        }),
      ];
      invokeMock.mockImplementation(async (cmd: string) => {
        if (cmd === "list_commitments_hub") return makePage(items);
        return undefined;
      });

      render(<CommitmentsHub />);
      await screen.findByText("Task one");
      expect(useAppStore.getState().activeView).toBe("meeting");

      fireEvent.click(screen.getByRole("button", { name: /^Open Weekly sync/ }));
      await waitFor(() => expect(selectSpy).toHaveBeenLastCalledWith("m1", 13_000));

      fireEvent.click(screen.getByRole("button", { name: /^Open No audio meeting/ }));
      await waitFor(() => expect(selectSpy).toHaveBeenLastCalledWith("m2", null));

      fireEvent.click(screen.getByRole("button", { name: /^Open Expired audio/ }));
      await waitFor(() => expect(selectSpy).toHaveBeenLastCalledWith("m3", null));

      fireEvent.click(screen.getByRole("button", { name: /^Open Near start/ }));
      await waitFor(() => expect(selectSpy).toHaveBeenLastCalledWith("m4", 0));
    } finally {
      useAppStore.setState({ selectMeeting: originalSelectMeeting });
    }
  });

  it("paginates with Load more using the current filters", async () => {
    const first = makeItem("c1", { text: "Send recap" });
    const second = makeItem("c2", { text: "Book venue" });
    const calls: CommitmentHubFilter[] = [];
    invokeMock.mockImplementation(async (cmd: string, args?: { filter?: CommitmentHubFilter }) => {
      if (cmd === "list_commitments_hub") {
        const filter = args?.filter ?? {};
        calls.push(filter);
        if (filter.offset === 1) {
          return makePage([second], {
            total: 2,
            open_count: 2,
            done_count: 0,
            owners: ["Ana", "Bo"],
          });
        }
        return makePage([first], {
          total: 2,
          open_count: 2,
          done_count: 0,
          owners: ["Ana", "Bo"],
        });
      }
      return undefined;
    });

    render(<CommitmentsHub />);
    await screen.findByText("Send recap");
    const more = screen.getByRole("button", { name: "Load more" });
    fireEvent.click(more);

    await waitFor(() => {
      expect(calls).toHaveLength(2);
    });
    expect(calls[1]).toEqual({ limit: 50, offset: 1, status: "open" });
    expect(await screen.findByText("Book venue")).toBeTruthy();
    expect(screen.getByText("Send recap")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Load more" })).toBeNull();
  });

  it("discards stale hub responses arriving out of order", async () => {
    let resolveFirst: ((page: CommitmentHubPage) => void) | null = null;
    invokeMock.mockImplementation((cmd: string, args?: { filter?: CommitmentHubFilter }) => {
      if (cmd !== "list_commitments_hub") return Promise.resolve(undefined);
      const filter = args?.filter ?? {};
      if (filter.status === "done") {
        return Promise.resolve(
          makePage([makeItem("c2", { text: "Done task", status: "done" })], {
            open_count: 1,
            done_count: 1,
          }),
        );
      }
      return new Promise<CommitmentHubPage>((resolve) => {
        resolveFirst = resolve;
      });
    });

    render(<CommitmentsHub />);
    expect(screen.getByRole("status").textContent).toBe("Loading commitments…");

    fireEvent.click(screen.getByRole("button", { name: /^Done/ }));
    expect(await screen.findByText("Done task")).toBeTruthy();

    await act(async () => {
      resolveFirst!(
        makePage([makeItem("c1", { text: "Stale open task", status: "open" })], {
          open_count: 1,
          done_count: 1,
        }),
      );
      await Promise.resolve();
    });
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(screen.queryByText("Stale open task")).toBeNull();
    expect(screen.getByText("Done task")).toBeTruthy();
  });
});
