import { memo, useRef } from "react";
import { formatTimestamp } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { usePlayerStore } from "../stores/playerStore";
import type { MeetingSpeaker, TranscriptSegment } from "../types/ipc";
import { SpeakerPicker } from "./SpeakerPicker";

const SMALL_BUTTON =
  "rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail";

interface TranscriptLineProps {
  segment: TranscriptSegment;
  speaker: MeetingSpeaker | undefined;
  /** The voice's first line carries its suggestion or "Auto-matched". */
  firstOfVoice: boolean;
  live: boolean;
  picking: boolean;
  onPick: (segmentId: string | null) => void;
}

/**
 * One line of the transcript. Memoised, because a long meeting has thousands of them and
 * only one changes at a time.
 */
export const TranscriptLine = memo(function TranscriptLine({
  segment,
  speaker,
  firstOfVoice,
  live,
  picking,
  onPick,
}: TranscriptLineProps) {
  const nameRef = useRef<HTMLButtonElement>(null);
  const { meeting_id: meetingId, speaker_label: label } = segment;
  const named = speaker?.state === "auto" || speaker?.state === "confirmed";
  const name = (named && speaker.speaker_name) || label;
  const showState = firstOfVoice && !live;

  const play = () =>
    usePlayerStore
      .getState()
      .playFrom(
        meetingId,
        segment.start_ms,
        segment.end_ms > segment.start_ms ? segment.end_ms : null,
      );

  return (
    <li
      data-seg-id={segment.id}
      style={{ contentVisibility: "auto", containIntrinsicSize: "auto 52px" }}
      className="rounded-control px-1.5 py-1 hover:bg-raised"
    >
      <div className="flex items-baseline justify-between gap-2 text-xs">
        {segment.track === "others" ? (
          <button
            ref={nameRef}
            type="button"
            disabled={live}
            title={live ? "Name speakers after the recording" : "Name this speaker"}
            onClick={() => onPick(picking ? null : segment.id)}
            className="truncate rounded-control text-left font-medium text-others hover:underline disabled:no-underline"
          >
            {name}
          </button>
        ) : (
          <span className="truncate font-medium text-me">{label}</span>
        )}
        {/* The text below does the same, so the keyboard does not need to stop here too. */}
        <button
          type="button"
          tabIndex={-1}
          onClick={play}
          aria-label={`Play from ${formatTimestamp(segment.start_ms)}`}
          className="shrink-0 rounded-control tabular-nums text-muted hover:text-ink"
        >
          {formatTimestamp(segment.start_ms)}
        </button>
      </div>

      {showState && speaker?.state === "suggested" && speaker.speaker_id !== null ? (
        <div className="mt-1 flex flex-wrap items-center gap-1.5 text-xs text-muted">
          {/* On its own line, so a long name never separates the two buttons. */}
          <span className="w-full truncate">Suggested: {speaker.speaker_name}</span>
          <button
            type="button"
            onClick={() =>
              speaker.speaker_id !== null &&
              void useAppStore.getState().assignSpeaker(meetingId, label, {
                kind: "existing",
                speaker_id: speaker.speaker_id,
              })
            }
            className={SMALL_BUTTON}
          >
            Confirm
          </button>
          <button
            type="button"
            onClick={() => void useAppStore.getState().dismissSpeaker(meetingId, label)}
            className={SMALL_BUTTON}
          >
            Dismiss
          </button>
        </div>
      ) : null}

      {showState && speaker?.state === "auto" ? (
        <div className="mt-1 flex flex-wrap items-center gap-1.5 text-xs text-muted">
          <span>Auto-matched</span>
          <button
            type="button"
            onClick={() => void useAppStore.getState().clearSpeaker(meetingId, label)}
            className={SMALL_BUTTON}
          >
            Undo
          </button>
          <button type="button" onClick={() => onPick(segment.id)} className={SMALL_BUTTON}>
            Change
          </button>
        </div>
      ) : null}

      <button
        type="button"
        onClick={play}
        className={`mt-0.5 block w-full rounded-control text-left text-sm ${
          segment.is_final ? "text-ink" : "italic text-muted"
        }`}
      >
        {segment.text}
      </button>

      {picking ? (
        <SpeakerPicker
          meetingId={meetingId}
          label={label}
          onClose={() => {
            onPick(null);
            nameRef.current?.focus();
          }}
        />
      ) : null}
    </li>
  );
});
