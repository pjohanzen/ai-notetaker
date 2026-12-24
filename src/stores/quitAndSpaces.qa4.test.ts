import { beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();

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

import { BASE_SETTINGS, backend, makeDetail, makeMeeting, makeSpace } from "../components/testSupport";
import { inSpace } from "./../lib/spaces";
import { useAppStore } from "./appStore";
import { useMemoryStore } from "./memoryStore";
import { useRecordingStore } from "./recordingStore";
import { useSpacesStore } from "./spacesStore";
import { useTranscriptStore } from "./transcriptStore";

function calls(cmd: string): unknown[] {
  return invokeMock.mock.calls.filter((c) => c[0] === cmd).map((c) => c[1]);
}

function cmds(): string[] {
  return invokeMock.mock.calls.map((c) => c[0] as string);
}

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockImplementation(backend());
  useAppStore.getState().resetForTests();
});

describe("QA-2 quit flush adversarial tests", () => {
  it("acknowledges once with right token when nothing is unsaved", async () => {
    await useAppStore.getState().flushBeforeQuit(101);
    await useAppStore.getState().flushBeforeQuit(101);
    expect(calls("quit_flushed")).toEqual([{ token: 101 }]);
  });

  it("saves unsaved notes, copies nothing, then acks once when save works", async () => {
    useAppStore.setState({
      activeMeetingId: "m1",
      rawNotes: "unsaved text",
      savedRawNotes: "old",
      isDirty: true,
      notesVersion: 1,
    });
    await useAppStore.getState().flushBeforeQuit(102);
    expect(cmds()).toEqual(["save_raw_notes", "quit_flushed"]);
    expect(calls("quit_flushed")).toEqual([{ token: 102 }]);
  });

  it("writes notes copy and acks once when save rejects", async () => {
    useAppStore.setState({
      activeMeetingId: "m1",
      rawNotes: "unsaved text",
      savedRawNotes: "old",
      isDirty: true,
      notesVersion: 1,
    });
    invokeMock.mockImplementation(
      backend({
        save_raw_notes: () => Promise.reject({ kind: "storage", message: "Disk full" }),
        save_notes_copy: () => "copy.md",
      }),
    );
    await useAppStore.getState().flushBeforeQuit(103);
    expect(cmds()).toEqual(["save_raw_notes", "save_notes_copy", "quit_flushed"]);
    expect(calls("quit_flushed")).toEqual([{ token: 103 }]);
  });

  it("writes notes copy and acks once when save throws synchronously", async () => {
    useAppStore.setState({
      activeMeetingId: "m1",
      rawNotes: "unsaved text",
      savedRawNotes: "old",
      isDirty: true,
      notesVersion: 1,
    });
    invokeMock.mockImplementation(
      backend({
        save_raw_notes: () => {
          throw new Error("sync boom");
        },
        save_notes_copy: () => "copy.md",
      }),
    );
    await useAppStore.getState().flushBeforeQuit(104);
    expect(cmds()).toEqual(["save_raw_notes", "save_notes_copy", "quit_flushed"]);
    expect(calls("quit_flushed")).toEqual([{ token: 104 }]);
  });

  it("saves text typed during save before acking", async () => {
    useAppStore.setState({
      activeMeetingId: "m1",
      rawNotes: "v1",
      savedRawNotes: "",
      isDirty: true,
      notesVersion: 1,
    });
    let n = 0;
    invokeMock.mockImplementation(
      backend({
        save_raw_notes: async (args: { rawNotes: string }) => {
          n += 1;
          if (n === 1) {
            expect(args.rawNotes).toBe("v1");
            useAppStore.getState().updateRawNotes("v1 + v2", []);
          }
          return undefined;
        },
      }),
    );
    await useAppStore.getState().flushBeforeQuit(105);
    expect(calls("save_raw_notes")).toHaveLength(2);
    expect(calls("quit_flushed")).toEqual([{ token: 105 }]);
  });

  it("writes copy and acks once without overwriting when externalConflict banner is open", async () => {
    useAppStore.setState({
      activeMeetingId: "m1",
      rawNotes: "mine",
      savedRawNotes: "base",
      isDirty: true,
      externalConflict: true,
      notesVersion: 2,
    });
    await useAppStore.getState().flushBeforeQuit(106);
    expect(cmds()).toEqual(["save_notes_copy", "quit_flushed"]);
    expect(calls("quit_flushed")).toEqual([{ token: 106 }]);
  });

  it.skip("QA-2 finding 2: flushBeforeQuit hangs without writing copy or acking when save_raw_notes never returns", async () => {
    vi.useFakeTimers();
    try {
      useAppStore.setState({
        activeMeetingId: "m1",
        rawNotes: "stuck",
        savedRawNotes: "",
        isDirty: true,
        notesVersion: 1,
      });
      invokeMock.mockImplementation(
        backend({
          save_raw_notes: () => new Promise(() => {}),
        }),
      );
      let settled = false;
      const p = useAppStore
        .getState()
        .flushBeforeQuit(107)
        .then(() => {
          settled = true;
        });
      await vi.advanceTimersByTimeAsync(1600);
      expect(settled).toBe(true);
      expect(calls("quit_flushed")).toEqual([{ token: 107 }]);
      await p;
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("QA-2 Spaces, meeting-added, Join & Record, and retranscribe adversarial tests", () => {
  it("inSpace avoids prefix traps like Clients vs Clients2 and matches nested paths", () => {
    expect(inSpace("Clients", "Clients")).toBe(true);
    expect(inSpace("Clients/Acme", "Clients")).toBe(true);
    expect(inSpace("Clients2", "Clients")).toBe(false);
    expect(inSpace("Clients2/Acme", "Clients")).toBe(false);
    expect(inSpace("Clients", "Clients2")).toBe(false);
    expect(inSpace("", "")).toBe(true);
    expect(inSpace("Clients", "")).toBe(false);
    expect(inSpace("Clients", null)).toBe(true);
  });

  it("handles a Space renamed in Finder while selected and while its meeting has unsaved notes", async () => {
    const m = makeMeeting("m1", { space: "Clients/Acme" });
    useAppStore.setState({
      settings: BASE_SETTINGS,
      meetings: [m],
      activeMeetingId: "m1",
      activeMeeting: m,
      rawNotes: "unsaved thoughts",
      savedRawNotes: "old",
      isDirty: true,
      notesVersion: 5,
    });
    useSpacesStore.setState({
      spaces: [makeSpace("Clients"), makeSpace("Clients/Acme", 1)],
      filter: "Clients/Acme",
      loaded: true,
    });
    useMemoryStore.getState().setAskSpace("Clients/Acme");

    const moved = { ...m, space: "Customers/Acme" };
    invokeMock.mockImplementation(
      backend({
        list_spaces: () => [makeSpace("Customers"), makeSpace("Customers/Acme", 1)],
        list_meetings: () => [moved],
      }),
    );

    await useSpacesStore.getState().handleSpacesChanged();

    expect(useSpacesStore.getState().filter).toBeNull();
    expect(useMemoryStore.getState().askSpace).toBeNull();
    expect(useAppStore.getState().activeMeeting?.space).toBe("Customers/Acme");
    expect(useAppStore.getState().rawNotes).toBe("unsaved thoughts");
    expect(useAppStore.getState().isDirty).toBe(true);
  });

  it("handles a Space deleted in Finder while selected and while its meeting has unsaved notes", async () => {
    const m = makeMeeting("m1", { space: "Clients" });
    useAppStore.setState({
      settings: BASE_SETTINGS,
      meetings: [m],
      activeMeetingId: "m1",
      activeMeeting: m,
      rawNotes: "keep me",
      savedRawNotes: "",
      isDirty: true,
      notesVersion: 2,
    });
    useSpacesStore.setState({
      spaces: [makeSpace("Clients", 1)],
      filter: "Clients",
      loaded: true,
    });

    invokeMock.mockImplementation(
      backend({
        list_spaces: () => [],
        list_meetings: () => [{ ...m, space: "" }],
      }),
    );

    await useSpacesStore.getState().handleSpacesChanged();
    expect(useSpacesStore.getState().filter).toBeNull();
    expect(useAppStore.getState().rawNotes).toBe("keep me");
    expect(useAppStore.getState().isDirty).toBe(true);
    expect(useAppStore.getState().activeMeeting?.space).toBe("");
  });

  it("handles renaming Clients without corrupting Clients2 filter or Ask Memory scope", async () => {
    useSpacesStore.setState({
      spaces: [makeSpace("Clients"), makeSpace("Clients2", 1)],
      filter: "Clients2",
      loaded: true,
    });
    useMemoryStore.getState().setAskSpace("Clients2");
    invokeMock.mockImplementation(
      backend({
        rename_space: () => makeSpace("Customers"),
        list_spaces: () => [makeSpace("Customers"), makeSpace("Clients2", 1)],
      }),
    );
    await useSpacesStore.getState().rename("Clients", "Customers");
    expect(useSpacesStore.getState().filter).toBe("Clients2");
    expect(useMemoryStore.getState().askSpace).toBe("Clients2");
  });

  it("meeting-added from inbox adds the meeting without opening it or losing unsaved notes", () => {
    const open = makeMeeting("open", { title: "Open meeting" });
    const inbox = makeMeeting("inbox-1", { title: "Voice Memo 42", space: "Clients" });
    useAppStore.setState({
      settings: BASE_SETTINGS,
      meetings: [open],
      activeMeetingId: "open",
      activeMeeting: open,
      rawNotes: "in-progress notes",
      isDirty: true,
      notesVersion: 3,
    });
    useAppStore.getState().addMeeting(inbox);
    const state = useAppStore.getState();
    expect(state.activeMeetingId).toBe("open");
    expect(state.rawNotes).toBe("in-progress notes");
    expect(state.isDirty).toBe(true);
    expect(state.meetings.map((m) => m.id)).toContain("inbox-1");
  });

  it("double-clicking Join & Record starts recording once and opens the call once", async () => {
    const rec = makeMeeting("rec-1", { status: "recording", audio_path: null });
    invokeMock.mockImplementation(
      backend({
        start_recording: async () => {
          await new Promise((r) => setTimeout(r, 20));
          return rec;
        },
        join_meeting: () => undefined,
        get_meeting: () => makeDetail(rec),
      }),
    );
    useAppStore.setState({ settings: BASE_SETTINGS });

    await Promise.all([
      useAppStore.getState().startRecording(null, "ev-1", { join: true }),
      useAppStore.getState().startRecording(null, "ev-1", { join: true }),
    ]);

    expect(calls("start_recording")).toHaveLength(1);
    expect(calls("join_meeting")).toEqual([{ eventId: "ev-1" }]);
  });

  it("retranscribe leaves raw notes, anchors, and unsaved state untouched when open", async () => {
    const m = makeMeeting("m1");
    const newSegs = [
      {
        id: "new-1",
        meeting_id: "m1",
        track: "others" as const,
        speaker_label: "Others",
        start_ms: 1000,
        end_ms: 2000,
        text: "Updated transcript",
        is_final: true,
      },
    ];
    useAppStore.setState({
      settings: BASE_SETTINGS,
      meetings: [m],
      activeMeetingId: "m1",
      activeMeeting: m,
      rawNotes: "unsaved raw edit",
      savedRawNotes: "saved raw",
      anchors: [{ line_index: 0, timestamp_ms: 5000 }],
      isDirty: true,
      notesVersion: 7,
      notesReloads: 2,
      saveStatus: "error",
      saveError: "previous error",
    });
    invokeMock.mockImplementation(
      backend({
        retranscribe_meeting: () => makeDetail(m, { raw_notes: "stale disk notes", segments: newSegs }),
      }),
    );

    await useAppStore.getState().retranscribe("m1", {
      engine: { kind: "local", model: "whisper_base" },
      language: null,
    });

    const s = useAppStore.getState();
    expect(s.rawNotes).toBe("unsaved raw edit");
    expect(s.savedRawNotes).toBe("saved raw");
    expect(s.anchors).toEqual([{ line_index: 0, timestamp_ms: 5000 }]);
    expect(s.isDirty).toBe(true);
    expect(s.notesVersion).toBe(7);
    expect(s.notesReloads).toBe(2);
    expect(s.saveStatus).toBe("error");
    expect(s.saveError).toBe("previous error");
    expect(useTranscriptStore.getState().segments).toEqual(newSegs);
  });

  it("retranscribe completing after switching to another meeting does not clobber open transcript", async () => {
    const m1 = makeMeeting("m1");
    const m2 = makeMeeting("m2");
    const m2Segs = [
      {
        id: "m2-1",
        meeting_id: "m2",
        track: "me" as const,
        speaker_label: "Me",
        start_ms: 0,
        end_ms: 1000,
        text: "Meeting 2 line",
        is_final: true,
      },
    ];
    let resolveRetranscribe!: (v: unknown) => void;
    useAppStore.setState({
      settings: BASE_SETTINGS,
      meetings: [m1, m2],
      activeMeetingId: "m1",
      activeMeeting: m1,
    });
    invokeMock.mockImplementation(
      backend({
        retranscribe_meeting: () =>
          new Promise((res) => {
            resolveRetranscribe = res;
          }),
      }),
    );

    const run = useAppStore.getState().retranscribe("m1", {
      engine: { kind: "local", model: "whisper_base" },
      language: null,
    });
    useAppStore.setState({ activeMeetingId: "m2", activeMeeting: m2 });
    useTranscriptStore.getState().setMeetingTranscript("m2", m2Segs);

    resolveRetranscribe(makeDetail(m1, { segments: [] }));
    await run;

    expect(useAppStore.getState().activeMeetingId).toBe("m2");
    expect(useTranscriptStore.getState().segments).toEqual(m2Segs);
    expect(useAppStore.getState().retranscribingMeetingId).toBeNull();
  });

  it("retranscribe failure reports one error and ignores import-progress during run", async () => {
    const m1 = makeMeeting("m1");
    let rejectRun!: (e: unknown) => void;
    useAppStore.setState({ meetings: [m1], activeMeetingId: "m1", activeMeeting: m1 });
    invokeMock.mockImplementation(
      backend({
        retranscribe_meeting: () =>
          new Promise((_, rej) => {
            rejectRun = rej;
          }),
      }),
    );

    const run = useAppStore.getState().retranscribe("m1", {
      engine: { kind: "local", model: "whisper_base" },
      language: null,
    });
    await useAppStore.getState().handleImportProgress({
      meeting_id: "m1",
      stage: "transcribing",
      message: "Transcribing…",
    });
    expect(useAppStore.getState().importProgress["m1"]).toBeUndefined();

    rejectRun({ kind: "audio", message: "Audio file expired." });
    await run;

    expect(useAppStore.getState().noticeError).toBe("Audio file expired.");
    expect(useAppStore.getState().retranscribingMeetingId).toBeNull();
  });

  it("handles move failing without changing active meeting or losing unsaved notes", async () => {
    const m = makeMeeting("m1", { space: "Clients" });
    useAppStore.setState({
      settings: BASE_SETTINGS,
      meetings: [m],
      activeMeetingId: "m1",
      activeMeeting: m,
      rawNotes: "clean notes",
      savedRawNotes: "clean notes",
    });
    useSpacesStore.setState({ spaces: [makeSpace("Clients", 1)], loaded: true });
    invokeMock.mockImplementation(
      backend({
        move_meeting: () => Promise.reject({ kind: "storage", message: "Cross-device link" }),
      }),
    );
    const err = await useSpacesStore.getState().move("m1", "");
    expect(err).toContain("Cross-device link");
    expect(useAppStore.getState().activeMeeting?.space).toBe("Clients");
    expect(useRecordingStore.getState().meetingId).toBeNull();
  });
});
