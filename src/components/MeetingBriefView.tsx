import { useMemo } from "react";
import { commitmentDetails } from "../lib/commitments";
import { joinTitle } from "../lib/join";
import { formatEventTime, formatMeetingDate } from "../lib/time";
import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore } from "../stores/appStore";
import { useMemoryStore } from "../stores/memoryStore";
import { useRecordingStore } from "../stores/recordingStore";
import type { Attendee, PastMeeting } from "../types/ipc";
import { AgendaList } from "./AgendaList";
import { CopyNoticeButton } from "./CopyNoticeButton";

const MAIN_BUTTON =
  "rounded-control bg-ink px-3.5 py-1.5 text-sm font-medium text-paper hover:opacity-90 disabled:opacity-50";
const OTHER_BUTTON =
  "rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40";

function formatAttendee(attendee: Attendee): string {
  if (attendee.name && attendee.email) {
    return `${attendee.name} (${attendee.email})`;
  }
  return attendee.name || attendee.email || "Unknown attendee";
}

function formatMatchReason(reason: PastMeeting["reason"]): string {
  switch (reason) {
    case "same_series":
      return "Same recurring meeting";
    case "shared_attendees":
      return "Shared attendees";
    case "similar_title":
      return "Similar title";
  }
}

export function MeetingBriefView() {
  const brief = useAgendaStore((s) => s.activeBrief);
  const loading = useAgendaStore((s) => s.loadingBrief);
  const error = useAgendaStore((s) => s.briefError);
  const closeBrief = useAgendaStore((s) => s.closeBrief);

  const selectMeeting = useAppStore((s) => s.selectMeeting);
  const startRecording = useAppStore((s) => s.startRecording);
  const isRecording = useRecordingStore((s) => s.meetingId !== null);
  const isRecordingActionPending = useAppStore((s) => s.isRecordingActionPending);
  const toggleCommitmentStatus = useMemoryStore((s) => s.toggleCommitmentStatus);
  const commitmentError = useMemoryStore((s) => s.commitmentError);

  const eventId = brief?.event.id ?? null;
  const agendaOwner = useMemo(
    () => (eventId ? ({ kind: "event", event_id: eventId } as const) : null),
    [eventId],
  );

  if (loading) {
    return (
      <section className="flex flex-1 items-center justify-center p-8 text-sm text-muted">
        Loading brief…
      </section>
    );
  }

  if (error) {
    return (
      <section className="flex flex-1 flex-col items-start justify-center gap-3 p-8">
        <p className="text-sm text-record" role="alert">
          {error}
        </p>
        <button
          type="button"
          onClick={closeBrief}
          className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail"
        >
          Close
        </button>
      </section>
    );
  }

  if (!brief) {
    return null;
  }

  const { event, past_meetings: pastMeetings, open_commitments: openCommitments } = brief;

  return (
    <section
      aria-label="Meeting brief"
      className="min-h-0 flex-1 overflow-y-auto px-6 py-6 lg:px-16"
    >
      <div className="max-w-2xl space-y-6">
        <header className="space-y-2 border-b border-line pb-4">
          <p className="text-xs text-muted">{event.calendar_name}</p>
          <h1 className="font-notes text-title text-ink">{event.title}</h1>
          <p className="text-sm tabular-nums text-muted">
            {formatEventTime(event.starts_at, event.ends_at)}
          </p>
          {event.attendees.length > 0 ? (
            <p className="text-xs text-muted">
              {event.attendees.map(formatAttendee).join(", ")}
            </p>
          ) : null}
          <div className="flex flex-wrap items-center gap-2 pt-2">
            {event.join_service ? (
              <button
                type="button"
                disabled={isRecording || isRecordingActionPending}
                title={joinTitle(event.join_service)}
                onClick={() => void startRecording(null, event.id, { join: true })}
                className={MAIN_BUTTON}
              >
                Join &amp; Record
              </button>
            ) : null}
            <button
              type="button"
              disabled={isRecording || isRecordingActionPending}
              onClick={() => void startRecording(null, event.id)}
              className={event.join_service ? OTHER_BUTTON : MAIN_BUTTON}
            >
              Start meeting
            </button>
            <CopyNoticeButton
              label="Copy disclosure notice"
              className={OTHER_BUTTON}
              errorIn="alert"
            />
            <button type="button" onClick={closeBrief} className={OTHER_BUTTON}>
              Close
            </button>
          </div>
        </header>

        <section className="space-y-3">
          <h2 className="text-xs font-medium text-muted">Last time</h2>
          {pastMeetings.length === 0 ? (
            <p className="text-xs text-muted">There is no history with these people yet.</p>
          ) : (
            <ul className="space-y-3">
              {pastMeetings.map((past) => (
                <li key={past.meeting_id}>
                  <button
                    type="button"
                    onClick={() => void selectMeeting(past.meeting_id)}
                    className="block w-full space-y-1.5 rounded-control border border-line bg-paper p-3 text-left hover:bg-rail"
                  >
                    <div className="flex items-baseline justify-between gap-2">
                      <span className="truncate text-sm font-medium text-ink">{past.title}</span>
                      <span className="shrink-0 text-xs tabular-nums text-muted">
                        {formatMeetingDate(past.created_at)}
                      </span>
                    </div>
                    <p className="text-xs text-muted">{formatMatchReason(past.reason)}</p>
                    {past.excerpt ? (
                      <blockquote className="border-l-2 border-line pl-3 font-notes text-sm text-ink">
                        {past.excerpt}
                      </blockquote>
                    ) : null}
                  </button>
                </li>
              ))}
            </ul>
          )}
        </section>

        <section className="space-y-3 border-t border-line pt-4">
          <h2 className="text-xs font-medium text-muted">Agenda</h2>
          {agendaOwner ? <AgendaList owner={agendaOwner} /> : null}
        </section>

        <section className="space-y-3 border-t border-line pt-4">
          <h2 className="text-xs font-medium text-muted">Open commitments</h2>
          {commitmentError ? (
            <p className="text-xs text-record" role="alert">
              {commitmentError}
            </p>
          ) : null}
          {openCommitments.length === 0 ? (
            <p className="text-xs text-muted">No open commitments from past meetings.</p>
          ) : (
            <ul className="space-y-2">
              {openCommitments.map((item) => {
                const isDone = item.status === "done";
                return (
                  <li
                    key={item.id}
                    className="flex items-start gap-2.5 rounded-control border border-line bg-paper px-3 py-2"
                  >
                    <input
                      id={`brief-commitment-${item.id}`}
                      type="checkbox"
                      checked={isDone}
                      onChange={() => void toggleCommitmentStatus(item)}
                      className="mt-0.5 shrink-0"
                    />
                    <div className="min-w-0 flex-1 space-y-0.5">
                      <label
                        htmlFor={`brief-commitment-${item.id}`}
                        className={`block font-notes text-sm ${
                          isDone ? "text-muted line-through" : "text-ink"
                        }`}
                      >
                        {item.text}
                      </label>
                      <p className="text-xs text-muted">
                        {commitmentDetails(item)}
                      </p>
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </section>
      </div>
    </section>
  );
}
