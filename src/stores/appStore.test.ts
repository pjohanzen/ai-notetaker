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

    expect(order).toEqual(["save_raw_notes:m1", "get_meeting:m2"]);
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
});
