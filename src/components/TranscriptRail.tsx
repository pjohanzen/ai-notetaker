import { useEffect, useMemo, useRef, useState } from "react";
import { useAppStore } from "../stores/appStore";
import { useRecordingStore } from "../stores/recordingStore";
import { useTranscriptStore } from "../stores/transcriptStore";
import type { Meeting, SttStatusEvent, Track } from "../types/ipc";
import { TranscriptLine } from "./TranscriptLine";

const BOTTOM_THRESHOLD_PX = 48;

function isAudioAvailable(meeting: Meeting): boolean {
  if (!meeting.audio_path) return false;
  if (!meeting.audio_expires_at) return true;
  const expiresMs = Date.parse(meeting.audio_expires_at);
  return Number.isNaN(expiresMs) || expiresMs > Date.now();
}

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
  const activeMeeting = useAppStore((s) => s.activeMeeting);
  const activeRail = useAppStore((s) => s.activeRail);
  const speakers = useAppStore((s) => s.speakers);
  const speakerError = useAppStore((s) => s.speakerError);
  const clearSpeakerError = useAppStore((s) => s.clearSpeakerError);
  const retranscribingMeetingId = useAppStore((s) => s.retranscribingMeetingId);
  const setRetranscribeMeetingId = useAppStore((s) => s.setRetranscribeMeetingId);
  const recordingMeetingId = useRecordingStore((s) => s.meetingId);
  const segments = useTranscriptStore((s) => s.segments);
  const sttStatus = useTranscriptStore((s) => s.sttStatus);
  const pendingScrollMs = useTranscriptStore((s) => s.pendingScrollMs);
  const transcriptNotice = useTranscriptStore((s) => s.transcriptNotice);
  const clearPendingScroll = useTranscriptStore((s) => s.clearPendingScroll);
  const clearTranscriptNotice = useTranscriptStore((s) => s.clearTranscriptNotice);

  const listRef = useRef<HTMLDivElement>(null);
  const [following, setFollowing] = useState(true);
  const [pickingId, setPickingId] = useState<string | null>(null);
  const isLive = activeMeetingId !== null && activeMeetingId === recordingMeetingId;

  const speakerByLabel = useMemo(() => new Map(speakers.map((s) => [s.label, s])), [speakers]);

  const firstLineOfVoice = useMemo(() => {
    const seen = new Set<string>();
    const first = new Set<string>();
    for (const seg of segments) {
      if (seg.track === "others" && !seen.has(seg.speaker_label)) {
        seen.add(seg.speaker_label);
        first.add(seg.id);
      }
    }
    return first;
  }, [segments]);

  useEffect(() => {
    setFollowing(true);
    setPickingId(null);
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

  const statusBanner = formatSttBanner(sttStatus);
  const isRetranscribingThis =
    activeMeeting !== null && retranscribingMeetingId === activeMeeting.id;
  const canShowRetranscribe =
    activeMeeting !== null &&
    !isLive &&
    activeMeeting.status !== "recording" &&
    (isRetranscribingThis || activeMeeting.status !== "processing") &&
    isAudioAvailable(activeMeeting);

  return (
    <aside
      aria-label="Transcript"
      className="relative flex h-full w-64 shrink-0 flex-col border-l border-line bg-rail lg:w-72"
    >
      <div className="flex h-9 shrink-0 items-center justify-between gap-2 border-b border-line px-3">
        <h2 className="text-xs font-medium text-muted">Transcript</h2>
        {isLive && !following ? (
          <button
            type="button"
            onClick={jumpToLatest}
            className="shrink-0 whitespace-nowrap rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-raised"
          >
            Jump to latest
          </button>
        ) : canShowRetranscribe ? (
          <button
            type="button"
            disabled={retranscribingMeetingId !== null}
            onClick={() => setRetranscribeMeetingId(activeMeeting.id)}
            className="shrink-0 whitespace-nowrap rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-raised disabled:opacity-50"
          >
            {isRetranscribingThis ? "Transcribing…" : "Transcribe again"}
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
            {segments.map((seg) => (
              <TranscriptLine
                key={seg.id}
                segment={seg}
                speaker={seg.track === "others" ? speakerByLabel.get(seg.speaker_label) : undefined}
                firstOfVoice={firstLineOfVoice.has(seg.id)}
                live={isLive}
                picking={!isLive && pickingId === seg.id}
                onPick={setPickingId}
              />
            ))}
          </ul>
        )}
      </div>
    </aside>
  );
}
