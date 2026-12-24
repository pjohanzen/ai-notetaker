import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
const writeText = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));

import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore } from "../stores/appStore";
import { useRecordingStore } from "../stores/recordingStore";
import type { CalendarEvent, MeetingBrief } from "../types/ipc";
import { InlineStatusBar } from "./InlineStatusBar";
import { MeetingBriefView } from "./MeetingBriefView";
import { TopBar } from "./TopBar";
import { UpcomingSection } from "./UpcomingSection";
import { BASE_SETTINGS, backend, makeDetail, makeMeeting, type Handlers } from "./testSupport";

const ZOOM_EVENT: CalendarEvent = {
  id: "ev-zoom",
  series_id: null,
  title: "Design review",
  starts_at: "2099-01-01T10:00:00Z",
  ends_at: "2099-01-01T11:00:00Z",
  calendar_name: "Work",
  attendees: [],
  join_service: "zoom",
};
const PLAIN_EVENT: CalendarEvent = { ...ZOOM_EVENT, id: "ev-plain", title: "Lunch", join_service: null };

function brief(event: CalendarEvent): MeetingBrief {
  return { event, past_meetings: [], open_commitments: [] };
}

function use(handlers: Handlers = {}) {
  invokeMock.mockImplementation(
    backend({
      start_recording: () => makeMeeting("rec"),
      get_meeting: () => makeDetail(makeMeeting("rec")),
      join_meeting: () => undefined,
      ...handlers,
    }),
  );
}

function commands(): string[] {
  return invokeMock.mock.calls.map((call) => call[0] as string);
}

beforeEach(() => {
  invokeMock.mockReset();
  writeText.mockReset();
  writeText.mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  useAppStore.getState().resetForTests();
  useAppStore.setState({ settings: BASE_SETTINGS, bootstrapped: true });
  use();
});

afterEach(() => cleanup());

describe("Join & Record", () => {
  it("starts the recording first, then opens the call", async () => {
    await useAppStore.getState().startRecording(null, "ev-zoom", { join: true });
    const order = commands().filter((c) => c === "start_recording" || c === "join_meeting");
    expect(order).toEqual(["start_recording", "join_meeting"]);
    expect(invokeMock).toHaveBeenCalledWith("join_meeting", { eventId: "ev-zoom" });
    expect(useRecordingStore.getState().meetingId).toBe("rec");
  });

  it("does not open the call when the recording does not start", async () => {
    use({
      start_recording: () => {
        throw { kind: "audio", message: "No microphone." };
      },
    });
    await useAppStore.getState().startRecording(null, "ev-zoom", { join: true });
    expect(commands()).not.toContain("join_meeting");
    expect(useAppStore.getState().noticeError).toContain("No microphone.");
  });

  it("keeps recording when the call cannot be opened, and says so", async () => {
    use({
      join_meeting: () => {
        throw { kind: "not_found", message: "This event has no call link." };
      },
    });
    await useAppStore.getState().startRecording(null, "ev-zoom", { join: true });
    await waitFor(() =>
      expect(useAppStore.getState().noticeError).toBe("This event has no call link."),
    );
    expect(useRecordingStore.getState().meetingId).toBe("rec");
    expect(commands()).not.toContain("stop_recording");
  });

  it("still joins after Leave without saving?", async () => {
    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      rawNotes: "unsaved",
      isDirty: true,
      notesVersion: 1,
    });
    use({
      save_raw_notes: () => {
        throw { kind: "storage", message: "The disk is full." };
      },
    });
    await useAppStore.getState().startRecording(null, "ev-zoom", { join: true });
    expect(commands()).not.toContain("start_recording");
    await act(() => useAppStore.getState().confirmDialog!.onConfirm());
    await waitFor(() => expect(commands()).toContain("join_meeting"));
    const order = commands().filter((c) => c === "start_recording" || c === "join_meeting");
    expect(order).toEqual(["start_recording", "join_meeting"]);
  });

  it("is offered for an event with a call, under the event, in the brief and in the ready line", () => {
    useAgendaStore.setState({
      permission: "granted",
      events: [ZOOM_EVENT, PLAIN_EVENT],
      selectedEventId: "ev-zoom",
      activeBrief: brief(ZOOM_EVENT),
      readyBrief: brief(ZOOM_EVENT),
    });
    render(
      <>
        <UpcomingSection />
        <MeetingBriefView />
        <InlineStatusBar />
      </>,
    );
    const joins = screen.getAllByRole("button", { name: "Join & Record" });
    expect(joins).toHaveLength(3);
    for (const join of joins) {
      expect(join.getAttribute("title")).toBe("Starts recording, then opens Zoom");
    }
    // The ready line offers Join & Record in place of Start meeting; the brief offers both.
    expect(screen.getAllByRole("button", { name: "Start meeting" })).toHaveLength(1);
    expect(screen.getAllByRole("button", { name: "Join & Record" })[0]!.closest("li")).toBeTruthy();
  });

  it("is absent for an event without a call", () => {
    useAgendaStore.setState({
      permission: "granted",
      events: [PLAIN_EVENT],
      selectedEventId: "ev-plain",
      activeBrief: brief(PLAIN_EVENT),
      readyBrief: brief(PLAIN_EVENT),
    });
    render(
      <>
        <UpcomingSection />
        <MeetingBriefView />
        <InlineStatusBar />
      </>,
    );
    expect(screen.queryByRole("button", { name: "Join & Record" })).toBeNull();
    expect(screen.getAllByRole("button", { name: "Start meeting" })).toHaveLength(2);
  });

  it("is disabled while something records, and passes the event and join from the brief", async () => {
    useAgendaStore.setState({ selectedEventId: "ev-zoom", activeBrief: brief(ZOOM_EVENT) });
    render(<MeetingBriefView />);
    fireEvent.click(screen.getByRole("button", { name: "Join & Record" }));
    await waitFor(() => expect(commands()).toContain("join_meeting"));
    expect(invokeMock).toHaveBeenCalledWith("start_recording", {
      title: null,
      eventId: "ev-zoom",
      space: null,
    });

    act(() =>
      useRecordingStore.getState().applyRecordingState({ meeting_id: "rec", elapsed_ms: 0 }),
    );
    // Starting closed the brief; open it again while that recording runs.
    act(() =>
      useAgendaStore.setState({ selectedEventId: "ev-zoom", activeBrief: brief(ZOOM_EVENT) }),
    );
    expect(
      (screen.getByRole("button", { name: "Join & Record" }) as HTMLButtonElement).disabled,
    ).toBe(true);
  });
});

describe("Copy notice", () => {
  it("copies the saved notice from the top bar while recording", async () => {
    useAppStore.setState({
      settings: { ...BASE_SETTINGS, disclosure_notice: "This call is being noted." },
      activeMeetingId: "rec",
      activeMeeting: makeMeeting("rec"),
    });
    useRecordingStore.getState().applyRecordingState({ meeting_id: "rec", elapsed_ms: 0 });
    render(<TopBar />);
    const button = screen.getByRole("button", { name: "Copy notice" });
    expect(button.getAttribute("title")).toBe(
      "Copy the disclosure notice to paste into the call's chat",
    );
    fireEvent.click(button);
    await waitFor(() => expect(button.textContent).toBe("Copied"));
    expect(writeText).toHaveBeenCalledWith("This call is being noted.");
    expect(useAppStore.getState().liveAnnouncement).toBe("Copied");
    expect(commands()).not.toContain("join_meeting");
  });

  it("is not in the top bar when nothing records", () => {
    useAppStore.setState({ activeMeetingId: "m1", activeMeeting: makeMeeting("m1") });
    render(<TopBar />);
    expect(screen.queryByRole("button", { name: "Copy notice" })).toBeNull();
  });

  it("says so in the status bar when the top bar's copy fails", async () => {
    writeText.mockRejectedValue(new Error("denied"));
    useAppStore.setState({ activeMeetingId: "rec", activeMeeting: makeMeeting("rec") });
    useRecordingStore.getState().applyRecordingState({ meeting_id: "rec", elapsed_ms: 0 });
    render(<TopBar />);
    fireEvent.click(screen.getByRole("button", { name: "Copy notice" }));
    await waitFor(() =>
      expect(useAppStore.getState().noticeError).toBe(
        "Could not copy the notice to the clipboard.",
      ),
    );
  });

  it("copies from the brief, and shows a failure beside the button", async () => {
    useAgendaStore.setState({ selectedEventId: "ev-plain", activeBrief: brief(PLAIN_EVENT) });
    render(<MeetingBriefView />);
    fireEvent.click(screen.getByRole("button", { name: "Copy disclosure notice" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(BASE_SETTINGS.disclosure_notice));

    writeText.mockRejectedValue(new Error("denied"));
    fireEvent.click(screen.getByRole("button", { name: /Copied|Copy disclosure notice/ }));
    expect((await screen.findByRole("alert")).textContent).toBe(
      "Could not copy the notice to the clipboard.",
    );
  });
});
