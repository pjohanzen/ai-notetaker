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
  };
}

describe("QA-3: proved event-order findings", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    useAppStore.getState().resetForTests();
  });

  it.skip("QA-3 finding 1: typing while reloadActiveMeetingFromDisk is in flight is silently lost when get_meeting resolves", async () => {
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

  it.skip("QA-3 finding 2: selectMeeting re-reads stale disk text after handleOutsideRecording already opened that meeting, wiping typed notes from screen", async () => {
    let resolveSaveM1: (() => void) | null = null;
    let resolveGetRec: ((detail: MeetingDetail) => void) | null = null;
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
        // First get_meeting comes from openStartedMeeting(fetchMetadata=true); second from selectMeeting("rec-1").
        if (resolveGetRec === null && useAppStore.getState().loadingMeetingDetail) {
          return new Promise<MeetingDetail>((resolve) => {
            resolveGetRec = resolve;
          });
        }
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

    // m1 finishes saving: handleOutsideRecording opens rec-1, then selectMeeting("rec-1")
    // resumes past leaveNotes and starts get_meeting("rec-1") even though rec-1 is already open.
    resolveSaveM1!();
    await outside;
    for (let i = 0; i < 20; i++) await Promise.resolve();
    expect(useAppStore.getState().activeMeetingId).toBe("rec-1");
    expect(resolveGetRec).not.toBeNull();

    // Person types notes into rec-1 while selectMeeting's redundant get_meeting is in flight.
    useAppStore.getState().updateRawNotes("important notes in rec-1", []);

    // Redundant get_meeting("rec-1") resolves with the old empty string read before typing.
    resolveGetRec!(makeDetail("rec-1", ""));
    await selecting;

    // Screen and savedRawNotes must still show the typed notes, not revert to "".
    expect(disk.get("rec-1")).toBe("important notes in rec-1");
    expect(useAppStore.getState().rawNotes).toBe("important notes in rec-1");
    expect(useAppStore.getState().savedRawNotes).toBe("important notes in rec-1");
  });

  it.skip("QA-3 finding 3: clicking Reload then Keep mine while a prior save is in flight desyncs screen from disk", async () => {
    let rejectFirstSave: ((err: unknown) => void) | null = null;
    let resolveKeepMine: (() => void) | null = null;
    let resolveReloadRead: ((detail: MeetingDetail) => void) | null = null;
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
        return new Promise<MeetingDetail>((resolve) => {
          resolveReloadRead = resolve;
        });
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

    // First save rejects with conflict; both Reload and Keep mine now run concurrently.
    rejectFirstSave!({ kind: "conflict", message: "Changed in another app." });
    await firstSave;
    for (let i = 0; i < 6; i++) await Promise.resolve();

    expect(resolveReloadRead).not.toBeNull();
    expect(resolveKeepMine).not.toBeNull();

    // Reload finishes first (puts "outside edit" on screen), then Keep mine finishes (writes "my local draft" to disk).
    resolveReloadRead!(makeDetail("m1", diskRaw));
    await reload;
    resolveKeepMine!();
    await keep;

    // When clean and settled, screen must match disk (not screen="outside edit" vs disk="my local draft").
    const state = useAppStore.getState();
    expect(state.isDirty).toBe(false);
    expect(state.rawNotes).toBe(diskRaw);
    expect(state.savedRawNotes).toBe(diskRaw);
  });
});
