import { useEffect, useRef, useState } from "react";
import { formatTimestamp } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { usePlayerStore } from "../stores/playerStore";
import { useRecordingStore } from "../stores/recordingStore";
import { useTranscriptStore } from "../stores/transcriptStore";
import type { SttStatusEvent, Track } from "../types/ipc";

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

export function TranscriptRail() {
  const activeMeetingId = useAppStore((s) => s.activeMeetingId);
  const transcriptOpen = useAppStore((s) => s.transcriptOpen);
  const playFrom = usePlayerStore((s) => s.playFrom);
  const recordingMeetingId = useRecordingStore((s) => s.meetingId);
  const segments = useTranscriptStore((s) => s.segments);
  const sttStatus = useTranscriptStore((s) => s.sttStatus);

  const listRef = useRef<HTMLDivElement>(null);
  const [following, setFollowing] = useState(true);
  const isLive = activeMeetingId !== null && activeMeetingId === recordingMeetingId;

  useEffect(() => {
    setFollowing(true);
  }, [activeMeetingId]);

  useEffect(() => {
    if (!following || !isLive) return;
    const el = listRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [segments, following, isLive]);

  if (!transcriptOpen) {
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

      <div
        ref={listRef}
        onScroll={handleScroll}
        className="flex-1 overflow-y-auto px-3 py-2"
      >
        {segments.length === 0 ? (
          <p className="py-3 text-xs text-muted">
            {isLive
              ? "Listening for speech…"
              : "No transcript for this meeting."}
          </p>
        ) : (
          <ul className="space-y-3">
            {segments.map((seg) => (
              <li
                key={seg.id}
                style={{
                  contentVisibility: "auto",
                  containIntrinsicSize: "auto 52px",
                }}
              >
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
                  className="block w-full rounded-control px-1.5 py-1 text-left hover:bg-raised"
                >
                  <div className="flex items-baseline justify-between gap-2 text-xs">
                    <span
                      className={`font-medium ${
                        seg.track === "me" ? "text-me" : "text-others"
                      }`}
                    >
                      {seg.speaker_label}
                    </span>
                    <span className="shrink-0 tabular-nums text-muted">
                      {formatTimestamp(seg.start_ms)}
                    </span>
                  </div>
                  <p
                    className={`mt-0.5 text-sm ${
                      seg.is_final ? "text-ink" : "italic text-muted"
                    }`}
                  >
                    {seg.text}
                  </p>
                </button>
              </li>
            ))}
          </ul>
        )}
      </div>
    </aside>
  );
}
