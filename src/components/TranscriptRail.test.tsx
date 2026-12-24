import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => path,
}));

import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore } from "../stores/appStore";
import { usePlayerStore } from "../stores/playerStore";
import { useTranscriptStore } from "../stores/transcriptStore";
import type { MeetingBrief, MemoryCitation, TranscriptSegment } from "../types/ipc";
import { useMemoryStore } from "../stores/memoryStore";
import { InlineStatusBar } from "./InlineStatusBar";
import { MemoryPanel } from "./MemoryPanel";
import { TranscriptRail } from "./TranscriptRail";

const segment = (id: string, start_ms: number): TranscriptSegment => ({
  id,
  meeting_id: "m1",
  track: "others",
  speaker_label: "Speaker 1",
  start_ms,
  end_ms: start_ms + 900,
  text: `Line ${id}`,
  is_final: true,
});

beforeEach(() => {
  invokeMock.mockReset();
  useAppStore.getState().resetForTests();
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("TranscriptRail", () => {
  it("gives the keyboard back to the name when naming is cancelled", () => {
    useAppStore.setState({ activeMeetingId: "m1" });
    useTranscriptStore.getState().setMeetingTranscript("m1", [segment("a", 0), segment("b", 5_000)]);
    render(<TranscriptRail />);

    const second = screen.getAllByRole("button", { name: "Speaker 1" })[1]!;
    fireEvent.click(second);
    const field = screen.getByRole("textbox", { name: "Name Speaker 1" });
    expect(document.activeElement).toBe(field);
    fireEvent.keyDown(field, { key: "Escape" });
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(document.activeElement).toBe(second);
  });

  it("forgets a scroll target and its notice when another meeting opens", () => {
    const store = useTranscriptStore.getState();
    store.setMeetingTranscript("m1", [segment("a", 0)]);
    store.requestScrollTo(5_000, "The recording is no longer kept.");
    store.setMeetingTranscript("m1", [segment("a", 0)]);
    expect(useTranscriptStore.getState().transcriptNotice).not.toBeNull();
    store.setMeetingTranscript("m2", []);
    expect(useTranscriptStore.getState()).toMatchObject({
      pendingScrollMs: null,
      transcriptNotice: null,
    });
  });
});

describe("citations", () => {
  const cite = (over: Partial<MemoryCitation>): MemoryCitation => ({
    meeting_id: "m2",
    meeting_title: "Launch",
    created_at: "2026-01-05T09:00:00Z",
    start_ms: 10_000,
    has_audio: true,
    ...over,
  });

  const open = async (citation: MemoryCitation, reply: () => unknown) => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "get_meeting") return reply();
      return cmd === "list_commitments" ? [] : undefined;
    });
    useAppStore.setState({ activeRail: "memory" });
    useMemoryStore.setState({
      messages: [
        {
          id: "1",
          question: "When?",
          answer: { text: "Friday [[0]]", citations: [citation], grounded: true, mode: "hybrid" },
          error: null,
          pending: false,
          keepLocal: false,
          space: null,
        },
      ],
    });
    render(<MemoryPanel />);
    await act(async () => {
      fireEvent.click(screen.getByRole("link", { name: /Open Launch/ }));
    });
  };

  const opened = (audio_path: string | null) => () => ({
    meeting: { id: "m2", title: "Launch", created_at: "", duration_sec: 60, audio_path },
    raw_notes: "",
    enhanced_notes: null,
    segments: [],
    anchors: [],
    speakers: [],
    attendees: [],
    enhanced_origins: [],
  });

  it("does not play anything when the meeting is gone", async () => {
    await open(cite({}), () => {
      throw { kind: "not_found", message: "Meeting not found." };
    });
    expect(usePlayerStore.getState().request).toBeNull();
    expect(useAppStore.getState().activeRail).toBe("memory");
  });

  it("opens the transcript when the recording expired after the answer", async () => {
    await open(cite({}), opened(null));
    await waitFor(() => expect(useAppStore.getState().activeRail).toBe("transcript"));
    expect(usePlayerStore.getState().request).toBeNull();
  });

  it("just opens the meeting for a passage from the notes", async () => {
    await open(cite({ start_ms: null, has_audio: false }), opened(null));
    expect(useAppStore.getState().activeMeetingId).toBe("m2");
    expect(useAppStore.getState().activeRail).toBe("memory");
    expect(useTranscriptStore.getState().transcriptNotice).toBeNull();
  });
});

describe("upcoming meeting in the status bar", () => {
  it("counts down and leaves when the meeting is over", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-01-05T08:55:00Z"));
    const brief: MeetingBrief = {
      event: {
        id: "e1",
        series_id: null,
        title: "Weekly sync",
        starts_at: "2026-01-05T09:00:00Z",
        ends_at: "2026-01-05T09:30:00Z",
        calendar_name: "Work",
        attendees: [],
        join_service: null,
      },
      past_meetings: [],
      open_commitments: [],
    };
    useAgendaStore.getState().setReadyBrief(brief);
    render(<InlineStatusBar />);
    expect(screen.getByText("Weekly sync starts in 5 minutes")).toBeTruthy();
    act(() => void vi.advanceTimersByTime(4 * 60_000));
    expect(screen.getByText("Weekly sync starts in 1 minute")).toBeTruthy();
    act(() => void vi.advanceTimersByTime(6 * 60_000));
    expect(screen.getByText("Weekly sync has started")).toBeTruthy();
    act(() => void vi.advanceTimersByTime(30 * 60_000));
    expect(screen.queryByText(/Weekly sync/)).toBeNull();
  });
});
