import { joinTitle } from "../lib/join";
import { formatMeetingDate } from "../lib/time";
import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore } from "../stores/appStore";
import { useRecordingStore } from "../stores/recordingStore";

const MAX_UPCOMING = 5;

export function UpcomingSection() {
  const permission = useAgendaStore((s) => s.permission);
  const events = useAgendaStore((s) => s.events);
  const selectedEventId = useAgendaStore((s) => s.selectedEventId);
  const eventsError = useAgendaStore((s) => s.eventsError);
  const requestAccess = useAgendaStore((s) => s.requestAccess);
  const openBrief = useAgendaStore((s) => s.openBrief);
  const openPrivacySettings = useAppStore((s) => s.openPrivacySettings);
  const startRecording = useAppStore((s) => s.startRecording);
  const startPending = useAppStore((s) => s.isRecordingActionPending);
  const isRecording = useRecordingStore((s) => s.meetingId !== null);

  if (permission === null) {
    return null;
  }

  const visibleEvents = events.slice(0, MAX_UPCOMING);

  return (
    <section aria-label="Upcoming" className="mb-3 space-y-1.5 border-b border-line pb-3">
      <h2 className="px-2 text-xs font-medium text-muted">Upcoming</h2>

      {eventsError ? (
        <p className="px-2 text-xs text-record" role="alert">
          {eventsError}
        </p>
      ) : null}

      {permission === "not_determined" ? (
        <div className="space-y-2 px-2">
          <p className="text-xs text-muted">Show upcoming meetings from your calendar.</p>
          <button
            type="button"
            onClick={() => void requestAccess()}
            className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
          >
            Allow access
          </button>
        </div>
      ) : permission === "denied" ? (
        <div className="space-y-2 px-2">
          <p className="text-xs text-muted">
            Calendar access is turned off. Enable it in System Settings to see upcoming meetings.
          </p>
          <button
            type="button"
            onClick={() => void openPrivacySettings("calendars")}
            className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
          >
            Open Calendar settings
          </button>
        </div>
      ) : permission !== "granted" ? (
        <p className="px-2 text-xs text-muted">Calendar access could not be checked.</p>
      ) : visibleEvents.length === 0 ? (
        eventsError ? null : (
          <p className="px-2 text-xs text-muted">Nothing in the next 24 hours.</p>
        )
      ) : (
        <ul className="space-y-0.5">
          {visibleEvents.map((event) => {
            const selected = event.id === selectedEventId;
            return (
              <li key={event.id}>
                <button
                  type="button"
                  onClick={() => void openBrief(event.id)}
                  aria-current={selected ? "true" : undefined}
                  className={`block w-full rounded-control px-2 py-1.5 text-left ${
                    selected ? "bg-raised text-ink" : "text-ink hover:bg-raised/60"
                  }`}
                >
                  <div className="truncate text-sm font-medium">{event.title}</div>
                  <div className="mt-0.5 truncate text-xs tabular-nums text-muted">
                    {formatMeetingDate(event.starts_at)}
                  </div>
                </button>
                {/* A sibling of the event's button, never inside it. */}
                {event.join_service ? (
                  <button
                    type="button"
                    disabled={isRecording || startPending}
                    title={joinTitle(event.join_service)}
                    onClick={() => void startRecording(null, event.id, { join: true })}
                    className="mb-1 ml-2 rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
                  >
                    Join &amp; Record
                  </button>
                ) : null}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
