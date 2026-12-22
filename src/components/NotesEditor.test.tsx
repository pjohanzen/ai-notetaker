import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Profiler } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLatestElapsedMs } from "../lib/levelBus";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

import { useAppStore } from "../stores/appStore";
import { useRecordingStore } from "../stores/recordingStore";
import { useTranscriptStore } from "../stores/transcriptStore";
import { NotesEditor } from "./NotesEditor";

describe("NotesEditor", () => {
  beforeEach(() => {
    useAppStore.getState().resetForTests();
    setLatestElapsedMs(12_000);
    useAppStore.setState({
      activeMeetingId: "m1",
      rawNotes: "- ask about budget",
      anchors: [{ line_index: 0, timestamp_ms: 2_000 }],
      isDirty: false,
    });
    useRecordingStore.getState().applyRecordingState({
      meeting_id: "m1",
      elapsed_ms: 12_000,
    });
    useTranscriptStore.getState().setMeetingTranscript("m1", []);
  });

  afterEach(() => {
    cleanup();
  });

  it("binds a new bullet anchor on Enter while recording", () => {
    render(<NotesEditor />);
    const textarea = screen.getByLabelText("My notes") as HTMLTextAreaElement;
    textarea.focus();
    textarea.setSelectionRange(textarea.value.length, textarea.value.length);

    fireEvent.keyDown(textarea, { key: "Enter" });

    expect(useAppStore.getState().rawNotes).toBe("- ask about budget\n- ");
    expect(useAppStore.getState().anchors).toEqual([
      { line_index: 0, timestamp_ms: 2_000 },
      { line_index: 1, timestamp_ms: 12_000 },
    ]);
  });

  it("binds and rebinds the line at the cursor on Cmd+Shift+M", () => {
    render(<NotesEditor />);
    const textarea = screen.getByLabelText("My notes") as HTMLTextAreaElement;
    textarea.focus();
    textarea.setSelectionRange(5, 5);

    setLatestElapsedMs(42_000);
    fireEvent.keyDown(textarea, { key: "m", metaKey: true, shiftKey: true });

    expect(useAppStore.getState().anchors).toEqual([
      { line_index: 0, timestamp_ms: 42_000 },
    ]);
  });

  it("restores text and anchors on Cmd+Z undo", () => {
    render(<NotesEditor />);
    const textarea = screen.getByLabelText("My notes") as HTMLTextAreaElement;
    textarea.focus();
    textarea.setSelectionRange(textarea.value.length, textarea.value.length);

    fireEvent.keyDown(textarea, { key: "Enter" });
    expect(useAppStore.getState().anchors).toHaveLength(2);

    fireEvent.keyDown(textarea, { key: "z", metaKey: true });
    expect(useAppStore.getState().rawNotes).toBe("- ask about budget");
    expect(useAppStore.getState().anchors).toEqual([
      { line_index: 0, timestamp_ms: 2_000 },
    ]);
  });

  it("does not re-render when live transcript segments arrive", () => {
    let renderCount = 0;
    render(
      <Profiler
        id="notes"
        onRender={() => {
          renderCount += 1;
        }}
      >
        <NotesEditor />
      </Profiler>,
    );

    const before = renderCount;
    act(() => {
      useTranscriptStore.getState().upsertSegment({
        id: "interim-others",
        meeting_id: "m1",
        track: "others",
        speaker_label: "Speaker 1",
        start_ms: 1_000,
        end_ms: 2_000,
        text: "Incoming live text",
        is_final: false,
      });
    });

    expect(renderCount).toBe(before);
  });
});
