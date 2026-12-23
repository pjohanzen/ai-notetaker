import { useEffect } from "react";
import { getLatestElapsedMs } from "../lib/levelBus";
import { formatTimestamp } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { useCopilotStore } from "../stores/copilotStore";
import { useRecordingStore } from "../stores/recordingStore";
import { useTranscriptStore } from "../stores/transcriptStore";
import type { MarkerKind } from "../types/ipc";

/** The most `create_marker` accepts. */
const MARKER_TEXT_MAX_CHARS = 500;

/** Cuts at a word, by characters, as Rust counts them. */
function clampMarkerText(text: string): string {
  const letters = [...text];
  if (letters.length <= MARKER_TEXT_MAX_CHARS) return text;
  const cut = letters.slice(0, MARKER_TEXT_MAX_CHARS - 1).join("");
  const lastSpace = cut.lastIndexOf(" ");
  return `${(lastSpace > 0 ? cut.slice(0, lastSpace) : cut).trimEnd()}…`;
}

function stripLeadingBullet(line: string): string {
  return line.replace(/^\s*(?:[-*•]|\d+[.)])\s+/, "").trim();
}

function focusedNotesLine(): string {
  const active = document.activeElement;
  if (!(active instanceof HTMLTextAreaElement) || active.dataset.notesEditor !== "true") {
    return "";
  }
  const value = active.value;
  const pos = active.selectionStart ?? 0;
  const lineStart = pos === 0 ? 0 : value.lastIndexOf("\n", pos - 1) + 1;
  const nextNl = value.indexOf("\n", pos);
  const lineEnd = nextNl === -1 ? value.length : nextNl;
  return stripLeadingBullet(value.slice(lineStart, lineEnd));
}

function latestFinalTranscriptLine(meetingId: string): string {
  const state = useTranscriptStore.getState();
  const cached = state.latestFinalTextByMeeting[meetingId];
  if (cached && cached.trim().length > 0) {
    return cached.trim();
  }
  if (state.meetingId === meetingId) {
    for (let i = state.segments.length - 1; i >= 0; i--) {
      const seg = state.segments[i];
      if (seg && seg.is_final && seg.text.trim().length > 0) {
        return seg.text.trim();
      }
    }
  }
  return "";
}

export function useMarkerShortcuts(): void {
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || !e.shiftKey || e.altKey) {
        return;
      }
      const key = e.key.toLowerCase();
      if (key !== "d" && key !== "a") {
        return;
      }

      const recordingMeetingId = useRecordingStore.getState().meetingId;
      if (!recordingMeetingId) {
        return;
      }

      e.preventDefault();
      const kind: MarkerKind = key === "d" ? "decision" : "action";
      // The editor shows the open meeting, which may not be the one recording.
      const notesLine =
        useAppStore.getState().activeMeetingId === recordingMeetingId ? focusedNotesLine() : "";
      const text = clampMarkerText(notesLine || latestFinalTranscriptLine(recordingMeetingId));
      if (!text) {
        const message = "Nothing to mark yet: type it in your notes first.";
        useCopilotStore.getState().setMarkerNotice(message);
        useAppStore.getState().announce(message);
        return;
      }

      const timestampMs = getLatestElapsedMs();
      void useCopilotStore
        .getState()
        .createMarker(recordingMeetingId, kind, timestampMs, text)
        .then((created) => {
          if (!created) return;
          const label = kind === "decision" ? "Decision" : "Action item";
          useAppStore.getState().announce(`${label} marked at ${formatTimestamp(timestampMs)}`);
          if (kind === "action") {
            void useAppStore
              .getState()
              .handleMeetingInsights({ meeting_id: recordingMeetingId, warning: null });
          }
        });
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, []);
}
