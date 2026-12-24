import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Meeting, MeetingDetail } from "../types/ipc";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

import { useAppStore } from "./appStore";

function makeMeeting(id: string, title = "Meeting"): Meeting {
  return {
    id,
    title,
    created_at: "2026-01-05T09:00:00Z",
    duration_sec: 60,
    audio_path: `/tmp/${id}.m4a`,
    audio_expires_at: null,
    status: "ready",
    vault_path: `/vault/${id}.md`,
    local_only: false,
    space: "",
    audio_layout: "me_others",
  };
}

function makeDetail(id: string, rawNotes: string): MeetingDetail {
  return {
    meeting: makeMeeting(id),
    raw_notes: rawNotes,
    enhanced_notes: null,
    segments: [],
    anchors: [],
    speakers: [],
    attendees: [],
    enhanced_origins: [],
  };
}

describe("QA-3: proved event-order findings", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    useAppStore.getState().resetForTests();
  });

  it("QA-3 finding 1: typing while reloadActiveMeetingFromDisk is in flight is silently lost when get_meeting resolves", async () => {
    let resolveRead: ((detail: MeetingDetail) => void) | null = null;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "get_meeting") {
        return new Promise<MeetingDetail>((resolve) => {
          resolveRead = resolve;
        });
      }
      return Promise.resolve(undefined);
    });

    useAppStore.setState({
      meetings: [makeMeeting("m1")],
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      rawNotes: "old local draft",
      savedRawNotes: "initial",
      isDirty: true,
      externalConflict: true,
      notesVersion: 1,
    });

    const reloading = useAppStore.getState().reloadActiveMeetingFromDisk();
    await Promise.resolve();
    expect(resolveRead).not.toBeNull();

    // Person types new notes while Reload's get_meeting is still in flight.
    useAppStore.getState().updateRawNotes("typed after clicking reload", []);

    resolveRead!(makeDetail("m1", "outside edit from disk"));
    await reloading;

    // Rule 1: text typed after clicking Reload must not be silently erased.
    expect(useAppStore.getState().rawNotes).toBe("typed after clicking reload");
    expect(useAppStore.getState().isDirty).toBe(true);
  });

  it("QA-3 finding 2: selectMeeting re-reads stale disk text after handleOutsideRecording already opened that meeting, wiping typed notes from screen", async () => {
    let resolveSaveM1: (() => void) | null = null;
    let slowReads = 0;
    const disk = new Map<string, string>([
      ["m1", "initial m1"],
      ["rec-1", ""],
    ]);

    invokeMock.mockImplementation((cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "list_commitments" || cmd === "list_speakers") {
        return Promise.resolve([]);
      }
      if (cmd === "save_raw_notes") {
        const id = String(args?.id);
        const rawNotes = String(args?.rawNotes);
        if (id === "m1" && resolveSaveM1 === null) {
          return new Promise<void>((resolve) => {
            resolveSaveM1 = () => {
              disk.set(id, rawNotes);
              resolve(undefined);
            };
          });
        }
        disk.set(id, rawNotes);
        return Promise.resolve(undefined);
      }
      if (cmd === "get_meeting" && args?.id === "rec-1") {
        // openStartedMeeting reads it for the attendees. selectMeeting("rec-1") must not read it too.
        if (useAppStore.getState().loadingMeetingDetail) slowReads += 1;
        return Promise.resolve(makeDetail("rec-1", disk.get("rec-1") ?? ""));
      }
      return Promise.resolve(undefined);
    });

    useAppStore.setState({
      meetings: [makeMeeting("m1")],
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      rawNotes: "unsaved m1 draft",
      savedRawNotes: "initial m1",
      isDirty: true,
      notesVersion: 1,
    });

    const recMeeting = makeMeeting("rec-1", "Outside recording");
    // Outside recording starts and waits for m1's notes to save.
    const outside = useAppStore.getState().handleOutsideRecording({
      meeting: recMeeting,
      recording: true,
      error: null,
    });
    await Promise.resolve();
    expect(resolveSaveM1).not.toBeNull();

    // While m1 is still saving, the person clicks rec-1 in the sidebar.
    const selecting = useAppStore.getState().selectMeeting("rec-1");
    await Promise.resolve();

    // m1 finishes saving: handleOutsideRecording opens rec-1, then selectMeeting("rec-1") goes on
    // and finds it open. It used to read it again, and put the old text over what was typed since.
    resolveSaveM1!();
    await outside;
    for (let i = 0; i < 20; i++) await Promise.resolve();
    expect(useAppStore.getState().activeMeetingId).toBe("rec-1");

    useAppStore.getState().updateRawNotes("important notes in rec-1", []);
    await selecting;
    await useAppStore.getState().flushRawNotes();
    expect(slowReads).toBe(0);
    expect(useAppStore.getState().loadingMeetingDetail).toBe(false);

    // Screen and savedRawNotes must still show the typed notes, not revert to "".
    expect(disk.get("rec-1")).toBe("important notes in rec-1");
    expect(useAppStore.getState().rawNotes).toBe("important notes in rec-1");
    expect(useAppStore.getState().savedRawNotes).toBe("important notes in rec-1");
  });

  it("QA-3 finding 3: clicking Reload then Keep mine while a prior save is in flight desyncs screen from disk", async () => {
    let rejectFirstSave: ((err: unknown) => void) | null = null;
    let resolveKeepMine: (() => void) | null = null;
    let reads = 0;
    let diskRaw = "outside edit";

    invokeMock.mockImplementation((cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "save_raw_notes") {
        if (args?.baseRawNotes !== null) {
          return new Promise<void>((_, reject) => {
            rejectFirstSave = reject;
          });
        }
        return new Promise<void>((resolve) => {
          resolveKeepMine = () => {
            diskRaw = String(args?.rawNotes);
            resolve(undefined);
          };
        });
      }
      if (cmd === "get_meeting") {
        reads += 1;
        return Promise.resolve(makeDetail("m1", diskRaw));
      }
      return Promise.resolve(undefined);
    });

    useAppStore.setState({
      meetings: [makeMeeting("m1")],
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      rawNotes: "my local draft",
      savedRawNotes: "initial",
      isDirty: true,
      notesVersion: 1,
    });

    // A normal save is already in flight when an outside edit arrives.
    const firstSave = useAppStore.getState().flushRawNotes();
    await Promise.resolve();
    expect(rejectFirstSave).not.toBeNull();

    await useAppStore.getState().handleVaultMeetingUpdated({
      meeting_id: "m1",
      change: "modified",
      title_changed: false,
      raw_changed: true,
      enhanced_changed: false,
      meeting: makeMeeting("m1"),
    });

    // Person clicks Reload (awaits old saveChain), then Keep mine (chains after old saveChain).
    const reload = useAppStore.getState().reloadActiveMeetingFromDisk();
    const keep = useAppStore.getState().keepMyRawNotes();

    // First save rejects with conflict. Keep mine was chosen last, so Reload must not run any more.
    rejectFirstSave!({ kind: "conflict", message: "Changed in another app." });
    await firstSave;
    for (let i = 0; i < 6; i++) await Promise.resolve();

    expect(reads).toBe(0);
    expect(resolveKeepMine).not.toBeNull();
    await reload;
    resolveKeepMine!();
    await keep;

    // When clean and settled, screen must match disk (not screen="outside edit" vs disk="my local draft").
    const state = useAppStore.getState();
    expect(diskRaw).toBe("my local draft");
    expect(state.isDirty).toBe(false);
    expect(state.rawNotes).toBe(diskRaw);
    expect(state.savedRawNotes).toBe(diskRaw);
  });

  // Found by the same model in longer runs, after findings 1 to 3 were fixed.

  function openM1(state: Partial<ReturnType<typeof useAppStore.getState>> = {}) {
    useAppStore.setState({
      meetings: [makeMeeting("m1"), makeMeeting("m2")],
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      rawNotes: "only on screen",
      savedRawNotes: "in the file",
      isDirty: true,
      notesVersion: 1,
      ...state,
    });
  }

  it("text given up stays unsaved when leaving then fails, and is asked about again", async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "save_raw_notes") return Promise.reject({ kind: "storage", message: "Disk full." });
      if (cmd === "get_meeting") return Promise.reject({ kind: "storage", message: "Unreadable." });
      return Promise.resolve([]);
    });
    openM1();

    for (let attempt = 0; attempt < 2; attempt++) {
      await useAppStore.getState().selectMeeting("m2");
      const dialog = useAppStore.getState().confirmDialog;
      expect(dialog?.title).toBe("Leave without saving?");
      useAppStore.setState({ confirmDialog: null });
      await dialog!.onConfirm();
      await vi.waitFor(() => expect(useAppStore.getState().noticeError).toContain("Unreadable."));

      const state = useAppStore.getState();
      expect(state.activeMeetingId).toBe("m1");
      expect(state.rawNotes).toBe("only on screen");
      expect(state.isDirty).toBe(true);
    }
  });

  it("Reload chosen while Keep mine is being written holds back saving until it is done", async () => {
    const writes: string[] = [];
    let finishKeep: (() => void) | null = null;
    let finishRead: ((detail: MeetingDetail) => void) | null = null;
    invokeMock.mockImplementation((cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "save_raw_notes") {
        writes.push(String(args?.rawNotes));
        return new Promise<void>((resolve) => {
          finishKeep = resolve;
        });
      }
      if (cmd === "get_meeting") {
        return new Promise<MeetingDetail>((resolve) => {
          finishRead = resolve;
        });
      }
      return Promise.resolve(undefined);
    });
    openM1({ externalConflict: true });

    const keep = useAppStore.getState().keepMyRawNotes();
    await vi.waitFor(() => expect(finishKeep).not.toBeNull());
    useAppStore.getState().updateRawNotes("typed, then given up for the file", []);
    const reload = useAppStore.getState().reloadActiveMeetingFromDisk();
    finishKeep!();
    await keep;
    await vi.waitFor(() => expect(finishRead).not.toBeNull());

    await useAppStore.getState().flushRawNotes();
    expect(writes).toEqual(["only on screen"]);

    finishRead!(makeDetail("m1", "only on screen"));
    await reload;
    const state = useAppStore.getState();
    expect(state.rawNotes).toBe("only on screen");
    expect(state.externalConflict).toBe(false);
    expect(state.isDirty).toBe(false);
  });

  it("an outside change during a Reload keeps the banner, since the read may have missed it", async () => {
    let finishRead: ((detail: MeetingDetail) => void) | null = null;
    invokeMock.mockImplementation((cmd: string) =>
      cmd === "get_meeting"
        ? new Promise<MeetingDetail>((resolve) => {
            finishRead = resolve;
          })
        : Promise.resolve(undefined),
    );
    openM1({ externalConflict: true });

    const reload = useAppStore.getState().reloadActiveMeetingFromDisk();
    await vi.waitFor(() => expect(finishRead).not.toBeNull());
    await useAppStore.getState().handleVaultMeetingUpdated({
      meeting_id: "m1",
      change: "modified",
      title_changed: false,
      raw_changed: true,
      enhanced_changed: false,
      meeting: makeMeeting("m1"),
    });
    finishRead!(makeDetail("m1", "first outside change"));
    await reload;

    expect(useAppStore.getState().rawNotes).toBe("first outside change");
    expect(useAppStore.getState().externalConflict).toBe(true);
  });

  it("a recording's notes already written in another app are shown when it opens", async () => {
    invokeMock.mockImplementation((cmd: string, args?: Record<string, unknown>) =>
      Promise.resolve(
        cmd === "get_meeting" ? makeDetail(String(args?.id), "agenda from elsewhere") : [],
      ),
    );
    openM1({ isDirty: false, rawNotes: "in the file" });

    const outside = { meeting: makeMeeting("rec-1"), recording: true, error: null };
    await useAppStore.getState().handleOutsideRecording(outside);
    await vi.waitFor(() => {
      expect(useAppStore.getState().rawNotes).toBe("agenda from elsewhere");
    });
    expect(useAppStore.getState().savedRawNotes).toBe("agenda from elsewhere");

    // Typed before the read came back: that stays.
    useAppStore.setState({ activeMeetingId: "m1", activeMeeting: makeMeeting("m1") });
    await useAppStore.getState().handleOutsideRecording(outside);
    useAppStore.getState().updateRawNotes("typed at once", []);
    for (let i = 0; i < 20; i++) await Promise.resolve();
    expect(useAppStore.getState().rawNotes).toBe("typed at once");
  });

  it("a meeting is read only after a save still on its way has landed", async () => {
    let failSave: ((error: unknown) => void) | null = null;
    const order: string[] = [];
    invokeMock.mockImplementation((cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "save_raw_notes") {
        order.push("save");
        if (order.length === 1) return Promise.reject({ kind: "storage", message: "Disk full." });
        return new Promise<void>((_, reject) => {
          failSave = reject;
        });
      }
      if (cmd === "get_meeting") {
        order.push("read");
        return Promise.resolve(makeDetail(String(args?.id), "in the file"));
      }
      return Promise.resolve([]);
    });
    openM1();

    await useAppStore.getState().selectMeeting("m2");
    const retry = useAppStore.getState().flushRawNotes();
    await vi.waitFor(() => expect(failSave).not.toBeNull());
    await useAppStore.getState().confirmDialog!.onConfirm();
    for (let i = 0; i < 50; i++) await Promise.resolve();
    expect(order).toEqual(["save", "save"]);

    failSave!({ kind: "storage", message: "Disk full." });
    await retry;
    await vi.waitFor(() => expect(useAppStore.getState().activeMeetingId).toBe("m2"));
    expect(order).toEqual(["save", "save", "read"]);
  });

  it("Reload chosen while Keep mine still waits for a save means nothing is overwritten", async () => {
    let failSave: ((error: unknown) => void) | null = null;
    const forced: unknown[] = [];
    invokeMock.mockImplementation((cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "save_raw_notes") {
        if (args?.baseRawNotes === null) {
          forced.push(args.rawNotes);
          return Promise.resolve(undefined);
        }
        return new Promise<void>((_, reject) => {
          failSave = reject;
        });
      }
      if (cmd === "get_meeting") return Promise.resolve(makeDetail("m1", "from the other app"));
      return Promise.resolve(undefined);
    });
    openM1();

    const save = useAppStore.getState().flushRawNotes();
    await vi.waitFor(() => expect(failSave).not.toBeNull());
    useAppStore.setState({ externalConflict: true });
    const keep = useAppStore.getState().keepMyRawNotes();
    const reload = useAppStore.getState().reloadActiveMeetingFromDisk();
    failSave!({ kind: "conflict", message: "Changed in another app." });
    await Promise.all([save, keep, reload]);

    expect(forced).toEqual([]);
    expect(useAppStore.getState().rawNotes).toBe("from the other app");
    expect(useAppStore.getState().externalConflict).toBe(false);
  });

  it("a save dropped with its deleted meeting does not count against the notes opened since", async () => {
    let finishFirst: (() => void) | null = null;
    const saved: unknown[] = [];
    invokeMock.mockImplementation((cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "save_raw_notes") {
        saved.push([args?.id, args?.rawNotes]);
        if (args?.id !== "m1") return Promise.resolve(undefined);
        return new Promise<void>((resolve) => {
          finishFirst = resolve;
        });
      }
      if (cmd === "get_meeting") return Promise.resolve(makeDetail(String(args?.id), ""));
      return Promise.resolve([]);
    });
    openM1();

    void useAppStore.getState().flushRawNotes();
    await vi.waitFor(() => expect(finishFirst).not.toBeNull());
    const closing = useAppStore.getState().leaveNotes(() => {});
    await useAppStore.getState().deleteMeeting("m1");
    await useAppStore.getState().handleOutsideRecording({
      meeting: makeMeeting("rec-1"),
      recording: true,
      error: null,
    });
    useAppStore.getState().updateRawNotes("typed in the recording", []);
    finishFirst!();

    expect(await closing).toBe(true);
    expect(useAppStore.getState().confirmDialog).toBeNull();
    expect(saved).toEqual([
      ["m1", "only on screen"],
      ["rec-1", "typed in the recording"],
    ]);
  });
});
