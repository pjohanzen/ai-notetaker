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

function meeting(id: string, title = "Meeting"): Meeting {
  return {
    id,
    title,
    created_at: "2026-01-05T09:00:00Z",
    duration_sec: 120,
    audio_path: `/tmp/${id}.m4a`,
    audio_expires_at: "2026-01-19T09:00:00Z",
    status: "ready",
    vault_path: `/vault/${id}.md`,
    local_only: false,
    space: "",
    audio_layout: "me_others",
  };
}

function detail(id: string, rawNotes: string, enhancedNotes: string | null = null): MeetingDetail {
  return {
    meeting: meeting(id),
    raw_notes: rawNotes,
    enhanced_notes: enhancedNotes,
    segments: [],
    anchors: [],
    speakers: [],
    attendees: [],
    enhanced_origins: [],
  };
}

describe("appStore", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    useAppStore.getState().resetForTests();
  });

  it("flushes dirty raw notes before switching meetings", async () => {
    const order: string[] = [];
    invokeMock.mockImplementation(async (cmd: string, args: { id?: string }) => {
      order.push(`${cmd}:${args?.id ?? ""}`);
      if (cmd === "save_raw_notes") return undefined;
      if (cmd === "get_meeting") return detail(args.id ?? "m2", "second notes");
      return undefined;
    });

    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: meeting("m1"),
      rawNotes: "- draft line",
      anchors: [{ line_index: 0, timestamp_ms: 4_000 }],
      isDirty: true,
      notesVersion: 1,
    });

    await useAppStore.getState().selectMeeting("m2");

    expect(order).toEqual(["save_raw_notes:m1", "get_meeting:m2", "list_commitments:"]);
    expect(useAppStore.getState().activeMeetingId).toBe("m2");
    expect(useAppStore.getState().rawNotes).toBe("second notes");
    expect(useAppStore.getState().isDirty).toBe(false);
  });

  it("never changes raw notes or anchors when enhancing notes", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "enhance_notes") {
        // Even if backend somehow echoed altered raw_notes, UI keeps its raw notes untouched.
        return {
          ...detail("m1", "COMPLETELY DIFFERENT", "- Summary [01:10]"),
          anchors: [],
        };
      }
      return undefined;
    });

    const originalRaw = "- my exact raw note";
    const originalAnchors = [{ line_index: 0, timestamp_ms: 70_000 }];

    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: meeting("m1"),
      rawNotes: originalRaw,
      anchors: originalAnchors,
      enhancedNotes: null,
      isDirty: false,
    });

    await useAppStore.getState().enhanceNotes("m1");

    expect(useAppStore.getState().rawNotes).toBe(originalRaw);
    expect(useAppStore.getState().anchors).toEqual(originalAnchors);
    expect(useAppStore.getState().enhancedNotes).toBe("- Summary [01:10]");
  });

  it("meeting-insights updates transcript, speakers, commitments and warning without touching unsaved raw notes or anchors", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "get_meeting") {
        return {
          ...detail("m1", "SERVER OVERWRITE ATTEMPT"),
          segments: [
            {
              id: "s1",
              meeting_id: "m1",
              track: "others",
              speaker_label: "Speaker 1",
              start_ms: 5_000,
              end_ms: 8_000,
              text: "Hello from background analysis",
              is_final: true,
            },
          ],
          speakers: [
            {
              label: "Speaker 1",
              speaker_id: "sp1",
              speaker_name: "Ana",
              state: "auto",
              score: 0.91,
            },
          ],
        };
      }
      if (cmd === "list_commitments") {
        return [
          {
            id: "c1",
            meeting_id: "m1",
            meeting_title: "Meeting",
            owner: "Ana",
            text: "Send recap",
            due_hint: "Friday",
            timestamp_ms: 5_000,
            status: "open",
            created_at: "2026-01-05T09:00:00Z",
          },
        ];
      }
      return undefined;
    });

    const unsavedRaw = "- unsaved draft typed right now";
    const unsavedAnchors = [{ line_index: 0, timestamp_ms: 12_000 }];

    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: meeting("m1"),
      rawNotes: unsavedRaw,
      anchors: unsavedAnchors,
      isDirty: true,
      notesVersion: 3,
      saveStatus: "idle",
    });

    await useAppStore.getState().handleMeetingInsights({
      meeting_id: "m1",
      warning: "Semantic search is not up to date.",
    });

    const state = useAppStore.getState();
    expect(state.rawNotes).toBe(unsavedRaw);
    expect(state.anchors).toEqual(unsavedAnchors);
    expect(state.isDirty).toBe(true);
    expect(state.notesVersion).toBe(3);
    expect(state.insightWarning).toBe("Semantic search is not up to date.");
    expect(state.speakers).toHaveLength(1);
    expect(state.speakers[0]?.speaker_name).toBe("Ana");
  });

  it("surfaces a fast import failure arriving before importAudio resolves", async () => {
    let resolveImport!: (value: Meeting) => void;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "import_audio") {
        return new Promise<Meeting>((resolve) => {
          resolveImport = resolve;
        });
      }
      return undefined;
    });

    const pending = useAppStore.getState().importAudio("/tmp/bad.m4a");

    // Backend emits failed before invoke("import_audio") resolves in JS.
    await useAppStore.getState().handleImportProgress({
      meeting_id: "imp-1",
      stage: "failed",
      message: "Unsupported audio codec.",
    });

    resolveImport(meeting("imp-1", "Bad import"));
    await pending;

    const state = useAppStore.getState();
    expect(state.importProgress["imp-1"]?.stage).toBe("failed");
    expect(state.noticeError).toBe("Unsupported audio codec.");
    expect(state.liveAnnouncement).toBe("Audio import failed");
  });

  it("keeps enhancedOrigins in sync with enhancedNotes across loads, enhances, and deletes", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "get_meeting") {
        return {
          ...detail("m1", "raw", "line one\n\nline two"),
          enhanced_origins: ["user", "neutral", "ai"],
        };
      }
      if (cmd === "enhance_notes") {
        return {
          ...detail("m1", "raw", "updated"),
          enhanced_origins: ["ai"],
        };
      }
      return undefined;
    });

    await useAppStore.getState().selectMeeting("m1");
    expect(useAppStore.getState().enhancedOrigins).toEqual(["user", "neutral", "ai"]);

    await useAppStore.getState().enhanceNotes("m1");
    expect(useAppStore.getState().enhancedNotes).toBe("updated");
    expect(useAppStore.getState().enhancedOrigins).toEqual(["ai"]);

    await useAppStore.getState().deleteMeeting("m1");
    expect(useAppStore.getState().enhancedNotes).toBeNull();
    expect(useAppStore.getState().enhancedOrigins).toEqual([]);
  });
});
