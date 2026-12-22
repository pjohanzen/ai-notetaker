import { useEffect, useState } from "react";
import { formatTimestamp } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { useRecordingStore } from "../stores/recordingStore";
import { LevelMeters } from "./LevelMeters";

export function TopBar() {
  const activeMeeting = useAppStore((s) => s.activeMeeting);
  const renameMeeting = useAppStore((s) => s.renameMeeting);
  const enhanceNotes = useAppStore((s) => s.enhanceNotes);
  const isEnhancing = useAppStore((s) => s.isEnhancing);
  const startRecording = useAppStore((s) => s.startRecording);
  const stopRecording = useAppStore((s) => s.stopRecording);
  const isRecordingActionPending = useAppStore((s) => s.isRecordingActionPending);
  const transcriptOpen = useAppStore((s) => s.transcriptOpen);
  const toggleTranscript = useAppStore((s) => s.toggleTranscript);
  const vaultMissing = useAppStore((s) => s.bootstrapped && s.settings !== null && !s.settings.vault_path);

  const recordingMeetingId = useRecordingStore((s) => s.meetingId);
  const elapsedSec = useRecordingStore((s) => s.elapsedSec);
  const isRecording = recordingMeetingId !== null;

  const [editingTitle, setEditingTitle] = useState(false);
  const [titleDraft, setTitleDraft] = useState("");

  useEffect(() => {
    setEditingTitle(false);
    setTitleDraft(activeMeeting?.title ?? "");
  }, [activeMeeting?.id, activeMeeting?.title]);

  const commitTitle = () => {
    setEditingTitle(false);
    if (!activeMeeting) return;
    const trimmed = titleDraft.trim();
    if (trimmed && trimmed !== activeMeeting.title) {
      void renameMeeting(activeMeeting.id, trimmed);
    } else {
      setTitleDraft(activeMeeting.title);
    }
  };

  return (
    <header className="flex h-12 shrink-0 items-center justify-between gap-3 border-b border-line bg-paper px-4">
      <div className="min-w-0 flex-1">
        {activeMeeting ? (
          editingTitle ? (
            <input
              type="text"
              aria-label="Meeting title"
              value={titleDraft}
              autoFocus
              onChange={(e) => setTitleDraft(e.target.value)}
              onBlur={commitTitle}
              onKeyDown={(e) => {
                if (e.key === "Enter") commitTitle();
                if (e.key === "Escape") {
                  setTitleDraft(activeMeeting.title);
                  setEditingTitle(false);
                }
              }}
              className="w-full max-w-sm rounded-control border border-line bg-raised px-2 py-0.5 text-sm font-semibold text-ink"
            />
          ) : (
            <button
              type="button"
              onClick={() => setEditingTitle(true)}
              title="Rename meeting"
              className="max-w-full truncate rounded-control px-1 py-0.5 text-left text-sm font-semibold text-ink hover:bg-rail"
            >
              {activeMeeting.title}
            </button>
          )
        ) : (
          <span className="text-sm text-muted">AI Notetaker</span>
        )}
      </div>

      <div className="flex shrink-0 items-center gap-3">
        {isRecording ? (
          <>
            <LevelMeters active />
            <span
              className="text-xs font-medium tabular-nums text-record"
              aria-label="Elapsed recording time"
            >
              {formatTimestamp(elapsedSec * 1000)}
            </span>
          </>
        ) : null}

        {isRecording ? (
          <button
            type="button"
            disabled={isRecordingActionPending}
            onClick={() => void stopRecording()}
            className="rounded-control bg-record px-3 py-1 text-xs font-medium text-on-record hover:opacity-90 disabled:opacity-50"
          >
            Stop
          </button>
        ) : (
          <button
            type="button"
            disabled={isRecordingActionPending || vaultMissing}
            onClick={() => void startRecording(null)}
            className="rounded-control border border-line bg-raised px-3 py-1 text-xs font-medium text-ink hover:bg-rail disabled:opacity-40"
          >
            Start
          </button>
        )}

        <button
          type="button"
          disabled={!activeMeeting || isEnhancing || isRecording}
          onClick={() => activeMeeting && void enhanceNotes(activeMeeting.id)}
          className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
        >
          {isEnhancing ? "Enhancing…" : "Enhance notes"}
        </button>

        <button
          type="button"
          aria-pressed={transcriptOpen}
          onClick={toggleTranscript}
          className={`rounded-control border border-line px-2.5 py-1 text-xs ${
            transcriptOpen ? "bg-rail text-ink" : "bg-paper text-muted hover:text-ink"
          }`}
        >
          Transcript
        </button>
      </div>
    </header>
  );
}
