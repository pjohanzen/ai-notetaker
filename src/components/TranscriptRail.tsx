import { useEffect, useMemo, useRef, useState } from "react";
import { formatTimestamp } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { usePlayerStore } from "../stores/playerStore";
import { useRecordingStore } from "../stores/recordingStore";
import { useTranscriptStore } from "../stores/transcriptStore";
import type { MeetingSpeaker, SttStatusEvent, Track } from "../types/ipc";

const BOTTOM_THRESHOLD_PX = 48;

function formatSttBanner(statuses: Partial<Record<Track, SttStatusEvent>>): string | null {
  const parts: string[] = [];
  for (const track of ["me", "others"] as const) {
    const status = statuses[track];
    if (!status) continue;
    const label = track === "me" ? "Mic" : "System";
    if (status.connection === "reconnecting") {
      parts.push(`${label} transcription reconnecting…`);
    } else if (status.connection === "connecting") {
      parts.push(`${label} transcription connecting…`);
    } else if (status.connection === "failed") {
      parts.push(`${label} transcription off${status.message ? `: ${status.message}` : ""}`);
    }
  }
  return parts.length > 0 ? parts.join(" · ") : null;
}

function formatMeetingCount(count: number): string {
  return count === 1 ? "1 meeting" : `${count} meetings`;
}

function displaySpeakerName(label: string, entry: MeetingSpeaker | undefined): string {
  if (entry && (entry.state === "auto" || entry.state === "confirmed") && entry.speaker_name) {
    return entry.speaker_name;
  }
  return label;
}

export function TranscriptRail() {
  const activeMeetingId = useAppStore((s) => s.activeMeetingId);
  const activeRail = useAppStore((s) => s.activeRail);
  const speakers = useAppStore((s) => s.speakers);
  const knownSpeakers = useAppStore((s) => s.knownSpeakers);
  const speakerError = useAppStore((s) => s.speakerError);
  const assignSpeaker = useAppStore((s) => s.assignSpeaker);
  const clearSpeaker = useAppStore((s) => s.clearSpeaker);
  const dismissSpeaker = useAppStore((s) => s.dismissSpeaker);
  const clearSpeakerError = useAppStore((s) => s.clearSpeakerError);
  const playFrom = usePlayerStore((s) => s.playFrom);
  const recordingMeetingId = useRecordingStore((s) => s.meetingId);
  const segments = useTranscriptStore((s) => s.segments);
  const sttStatus = useTranscriptStore((s) => s.sttStatus);
  const pendingScrollMs = useTranscriptStore((s) => s.pendingScrollMs);
  const transcriptNotice = useTranscriptStore((s) => s.transcriptNotice);
  const clearPendingScroll = useTranscriptStore((s) => s.clearPendingScroll);
  const clearTranscriptNotice = useTranscriptStore((s) => s.clearTranscriptNotice);

  const listRef = useRef<HTMLDivElement>(null);
  const [following, setFollowing] = useState(true);
  const [openPickerSegId, setOpenPickerSegId] = useState<string | null>(null);
  const [pickerQuery, setPickerQuery] = useState("");
  const isLive = activeMeetingId !== null && activeMeetingId === recordingMeetingId;

  const speakerByLabel = useMemo(() => {
    const map = new Map<string, MeetingSpeaker>();
    for (const s of speakers) {
      map.set(s.label, s);
    }
    return map;
  }, [speakers]);

  const firstSegmentIdByLabel = useMemo(() => {
    const map = new Map<string, string>();
    for (const seg of segments) {
      if (seg.track === "others" && !map.has(seg.speaker_label)) {
        map.set(seg.speaker_label, seg.id);
      }
    }
    return map;
  }, [segments]);

  useEffect(() => {
    setFollowing(true);
    setOpenPickerSegId(null);
    setPickerQuery("");
  }, [activeMeetingId]);

  useEffect(() => {
    if (!following || !isLive) return;
    const el = listRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [segments, following, isLive]);

  useEffect(() => {
    if (pendingScrollMs === null || activeRail !== "transcript" || segments.length === 0) {
      return;
    }
    let best = segments[0]!;
    let bestDist = Math.abs(best.start_ms - pendingScrollMs);
    for (let i = 1; i < segments.length; i++) {
      const seg = segments[i]!;
      const dist = Math.abs(seg.start_ms - pendingScrollMs);
      if (dist < bestDist) {
        best = seg;
        bestDist = dist;
      }
    }
    const target = listRef.current?.querySelector(`[data-seg-id="${CSS.escape(best.id)}"]`);
    if (target instanceof HTMLElement && typeof target.scrollIntoView === "function") {
      target.scrollIntoView({ block: "center" });
    }
    clearPendingScroll();
  }, [pendingScrollMs, activeRail, segments, clearPendingScroll]);

  if (activeRail !== "transcript") {
    return null;
  }

  const handleScroll = (e: React.UIEvent<HTMLDivElement>) => {
    const el = e.currentTarget;
    const distFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    setFollowing(distFromBottom <= BOTTOM_THRESHOLD_PX);
  };

  const jumpToLatest = () => {
    setFollowing(true);
    const el = listRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  };

  const openPicker = (segId: string) => {
    if (isLive) return;
    if (openPickerSegId === segId) {
      setOpenPickerSegId(null);
      setPickerQuery("");
    } else {
      setOpenPickerSegId(segId);
      setPickerQuery("");
    }
  };

  const closePicker = () => {
    setOpenPickerSegId(null);
    setPickerQuery("");
  };

  const normalizedQuery = pickerQuery.trim().toLowerCase();
  const filteredPeople = normalizedQuery
    ? knownSpeakers.filter((p) => p.name.toLowerCase().includes(normalizedQuery))
    : knownSpeakers;
  const statusBanner = formatSttBanner(sttStatus);

  return (
    <aside
      aria-label="Transcript"
      className="relative flex h-full w-72 shrink-0 flex-col border-l border-line bg-rail"
    >
      <div className="flex h-9 shrink-0 items-center justify-between border-b border-line px-3">
        <h2 className="text-xs font-medium text-muted">Transcript</h2>
        {isLive && !following ? (
          <button
            type="button"
            onClick={jumpToLatest}
            className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-raised"
          >
            Jump to latest
          </button>
        ) : null}
      </div>

      {statusBanner ? (
        <div
          role="status"
          className="border-b border-line bg-paper px-3 py-1.5 text-xs text-muted"
        >
          {statusBanner}
        </div>
      ) : null}

      {transcriptNotice ? (
        <div
          role="status"
          className="flex items-center justify-between gap-2 border-b border-line bg-paper px-3 py-1.5 text-xs text-muted"
        >
          <span>{transcriptNotice}</span>
          <button
            type="button"
            onClick={clearTranscriptNotice}
            className="shrink-0 rounded-control px-1.5 py-0.5 text-muted hover:text-ink"
          >
            Dismiss
          </button>
        </div>
      ) : null}

      {speakerError ? (
        <div
          role="alert"
          className="flex items-center justify-between gap-2 border-b border-line bg-paper px-3 py-1.5 text-xs text-record"
        >
          <span>{speakerError}</span>
          <button
            type="button"
            onClick={clearSpeakerError}
            className="shrink-0 rounded-control px-1.5 py-0.5 text-muted hover:text-ink"
          >
            Dismiss
          </button>
        </div>
      ) : null}

      <div
        ref={listRef}
        onScroll={handleScroll}
        className="flex-1 overflow-y-auto px-3 py-2"
      >
        {segments.length === 0 ? (
          <p className="py-3 text-xs text-muted">
            {isLive ? "Listening for speech…" : "No transcript for this meeting."}
          </p>
        ) : (
          <ul className="space-y-3">
            {segments.map((seg) => {
              const isOthers = seg.track === "others";
              const entry = isOthers ? speakerByLabel.get(seg.speaker_label) : undefined;
              const isFirstForLabel =
                isOthers && firstSegmentIdByLabel.get(seg.speaker_label) === seg.id;
              const shownName = isOthers
                ? displaySpeakerName(seg.speaker_label, entry)
                : seg.speaker_label;
              const pickerOpen = openPickerSegId === seg.id;
              const showSuggested =
                !isLive &&
                isFirstForLabel &&
                entry?.state === "suggested" &&
                entry.speaker_id !== null &&
                entry.speaker_name !== null;
              const showAuto = !isLive && isFirstForLabel && entry?.state === "auto";

              return (
                <li
                  key={seg.id}
                  data-seg-id={seg.id}
                  style={{
                    contentVisibility: "auto",
                    containIntrinsicSize: "auto 52px",
                  }}
                  className="rounded-control px-1.5 py-1 hover:bg-raised"
                >
                  <div className="flex items-baseline justify-between gap-2 text-xs">
                    {isOthers ? (
                      <button
                        type="button"
                        disabled={isLive}
                        onClick={() => openPicker(seg.id)}
                        className="truncate rounded-control text-left font-medium text-others hover:underline disabled:no-underline disabled:opacity-70"
                      >
                        {shownName}
                      </button>
                    ) : (
                      <span className="truncate font-medium text-me">{shownName}</span>
                    )}

                    <button
                      type="button"
                      onClick={() =>
                        activeMeetingId &&
                        playFrom(
                          activeMeetingId,
                          seg.start_ms,
                          seg.end_ms > seg.start_ms ? seg.end_ms : null,
                        )
                      }
                      aria-label={`Play from ${formatTimestamp(seg.start_ms)}`}
                      className="shrink-0 rounded-control tabular-nums text-muted hover:text-ink"
                    >
                      {formatTimestamp(seg.start_ms)}
                    </button>
                  </div>

                  {showSuggested ? (
                    <div className="mt-1 flex flex-wrap items-center gap-1.5 text-xs text-muted">
                      <span>Suggested: {entry.speaker_name}</span>
                      <button
                        type="button"
                        onClick={() =>
                          activeMeetingId &&
                          entry.speaker_id &&
                          void assignSpeaker(activeMeetingId, seg.speaker_label, {
                            kind: "existing",
                            speaker_id: entry.speaker_id,
                          })
                        }
                        className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                      >
                        Confirm
                      </button>
                      <button
                        type="button"
                        onClick={() =>
                          activeMeetingId &&
                          void dismissSpeaker(activeMeetingId, seg.speaker_label)
                        }
                        className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-muted hover:text-ink"
                      >
                        Dismiss
                      </button>
                    </div>
                  ) : null}

                  {showAuto ? (
                    <div className="mt-1 flex flex-wrap items-center gap-1.5 text-xs text-muted">
                      <span>Auto-matched</span>
                      <button
                        type="button"
                        onClick={() =>
                          activeMeetingId &&
                          void clearSpeaker(activeMeetingId, seg.speaker_label)
                        }
                        className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                      >
                        Undo
                      </button>
                      <button
                        type="button"
                        onClick={() => openPicker(seg.id)}
                        className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                      >
                        Change
                      </button>
                    </div>
                  ) : null}

                  <button
                    type="button"
                    onClick={() =>
                      activeMeetingId &&
                      playFrom(
                        activeMeetingId,
                        seg.start_ms,
                        seg.end_ms > seg.start_ms ? seg.end_ms : null,
                      )
                    }
                    className={`mt-0.5 block w-full text-left text-sm ${
                      seg.is_final ? "text-ink" : "italic text-muted"
                    }`}
                  >
                    {seg.text}
                  </button>

                  {pickerOpen ? (
                    <div
                      onKeyDown={(e) => {
                        if (e.key === "Escape") {
                          e.stopPropagation();
                          closePicker();
                        }
                      }}
                      className="mt-2 space-y-1.5 rounded-control border border-line bg-paper p-2"
                    >
                      <label htmlFor={`speaker-picker-${seg.id}`} className="sr-only">
                        Name {seg.speaker_label}
                      </label>
                      <input
                        id={`speaker-picker-${seg.id}`}
                        type="text"
                        autoFocus
                        value={pickerQuery}
                        onChange={(e) => setPickerQuery(e.target.value)}
                        placeholder="Type a name…"
                        className="w-full rounded-control border border-line bg-paper px-2 py-1 text-xs text-ink placeholder:text-muted"
                      />
                      <ul className="max-h-36 space-y-0.5 overflow-y-auto">
                        {filteredPeople.map((person) => (
                          <li key={person.id}>
                            <button
                              type="button"
                              onClick={() => {
                                if (!activeMeetingId) return;
                                void assignSpeaker(activeMeetingId, seg.speaker_label, {
                                  kind: "existing",
                                  speaker_id: person.id,
                                }).then((ok) => {
                                  if (ok) closePicker();
                                });
                              }}
                              className="flex w-full items-center justify-between gap-2 rounded-control px-2 py-1 text-left text-xs text-ink hover:bg-rail"
                            >
                              <span className="truncate font-medium">{person.name}</span>
                              <span className="shrink-0 tabular-nums text-muted">
                                {formatMeetingCount(person.meetings)}
                              </span>
                            </button>
                          </li>
                        ))}
                        {pickerQuery.trim().length > 0 ? (
                          <li>
                            <button
                              type="button"
                              onClick={() => {
                                if (!activeMeetingId) return;
                                void assignSpeaker(activeMeetingId, seg.speaker_label, {
                                  kind: "new",
                                  name: pickerQuery.trim(),
                                }).then((ok) => {
                                  if (ok) closePicker();
                                });
                              }}
                              className="block w-full rounded-control px-2 py-1 text-left text-xs text-ink hover:bg-rail"
                            >
                              Add {pickerQuery.trim()} as a new person
                            </button>
                          </li>
                        ) : null}
                      </ul>
                      <div className="flex justify-end">
                        <button
                          type="button"
                          onClick={closePicker}
                          className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-muted hover:text-ink"
                        >
                          Cancel
                        </button>
                      </div>
                    </div>
                  ) : null}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </aside>
  );
}
