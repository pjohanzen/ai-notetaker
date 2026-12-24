import { useEffect, useState } from "react";
import { spaceLabel } from "../lib/spaces";
import { formatTimestamp } from "../lib/time";
import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore } from "../stores/appStore";
import { useRecordingStore } from "../stores/recordingStore";
import { useSpacesStore } from "../stores/spacesStore";
import { CopyNoticeButton } from "./CopyNoticeButton";
import { LevelMeters } from "./LevelMeters";

export function TopBar() {
  // An open brief takes the place of the meeting, so its title and actions step aside.
  const briefOpen = useAgendaStore((s) => s.selectedEventId !== null);
  const openMeeting = useAppStore((s) => s.activeMeeting);
  const activeMeeting = briefOpen ? null : openMeeting;
  const attendees = useAppStore((s) => s.attendees);
  const settings = useAppStore((s) => s.settings);
  const renameMeeting = useAppStore((s) => s.renameMeeting);
  const enhanceNotes = useAppStore((s) => s.enhanceNotes);
  const isEnhancing = useAppStore((s) => s.isEnhancing);
  const startRecording = useAppStore((s) => s.startRecording);
  const stopRecording = useAppStore((s) => s.stopRecording);
  const isRecordingActionPending = useAppStore((s) => s.isRecordingActionPending);
  const togglePrivacyMode = useAppStore((s) => s.togglePrivacyMode);
  const activeRail = useAppStore((s) => s.activeRail);
  const toggleTranscript = useAppStore((s) => s.toggleTranscript);
  const toggleMemory = useAppStore((s) => s.toggleMemory);
  const toggleCopilot = useAppStore((s) => s.toggleCopilot);
  const setMoveMeetingId = useAppStore((s) => s.setMoveMeetingId);
  const setEchoSuppression = useAppStore((s) => s.setEchoSuppression);
  const spaceFilter = useSpacesStore((s) => s.filter);
  const transcriptOpen = activeRail === "transcript" && activeMeeting !== null;
  const vaultMissing = useAppStore((s) => s.bootstrapped && s.settings !== null && !s.settings.vault_path);

  const recordingMeetingId = useRecordingStore((s) => s.meetingId);
  const elapsedSec = useRecordingStore((s) => s.elapsedSec);
  const isRecording = recordingMeetingId !== null;
  const isLocalOnly = settings?.privacy_mode === "local_only";
  const bleedOn = settings?.echo_suppression === true;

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

  const attendeeNames = attendees
    .map((a) => a.name || a.email || "")
    .filter((s) => s.length > 0)
    .join(", ");

  return (
    <header className="flex min-h-12 shrink-0 flex-wrap items-center justify-between gap-3 border-b border-line bg-paper px-4 py-1.5">
      <div className="min-w-40 flex-1">
        {activeMeeting ? (
          <div>
            {editingTitle ? (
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
            )}
            <div className="flex min-w-0 items-center gap-1 text-xs text-muted">
              <button
                type="button"
                disabled={recordingMeetingId === activeMeeting.id}
                title={
                  recordingMeetingId === activeMeeting.id
                    ? "Stop the recording to move this meeting."
                    : "Move to another Space"
                }
                onClick={() => setMoveMeetingId(activeMeeting.id)}
                className="max-w-48 shrink-0 truncate rounded-control px-1 text-left hover:bg-rail hover:text-ink disabled:hover:bg-transparent"
              >
                {spaceLabel(activeMeeting.space)}
              </button>
              {attendeeNames ? <p className="min-w-0 truncate">{attendeeNames}</p> : null}
            </div>
          </div>
        ) : (
          <span className="text-sm text-muted">AI Notetaker</span>
        )}
      </div>

      {/* Wraps on its own row in a narrow window; the title keeps its 160 px. */}
      <div className="flex min-w-0 flex-wrap items-center justify-end gap-1.5">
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
            className="whitespace-nowrap rounded-control bg-record px-2.5 py-1 text-xs font-medium text-on-record hover:opacity-90 disabled:opacity-50"
          >
            Stop
          </button>
        ) : (
          <button
            type="button"
            disabled={isRecordingActionPending || vaultMissing}
            title={spaceFilter === null ? undefined : `Records into ${spaceLabel(spaceFilter)}`}
            onClick={() => void startRecording(null)}
            className="whitespace-nowrap rounded-control border border-line bg-raised px-2.5 py-1 text-xs font-medium text-ink hover:bg-rail disabled:opacity-40"
          >
            Start
          </button>
        )}

        {isRecording ? (
          <CopyNoticeButton
            label="Copy notice"
            title="Copy the disclosure notice to paste into the call's chat"
            errorIn="notice"
            className="whitespace-nowrap rounded-control border border-line bg-paper px-2.5 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
          />
        ) : null}

        {isRecording ? (
          <button
            type="button"
            role="switch"
            aria-checked={bleedOn}
            disabled={!settings}
            title={
              bleedOn
                ? "Speaker-bleed suppression is on"
                : "Turn on speaker-bleed suppression (for calls without headphones)"
            }
            onClick={() => void setEchoSuppression(!bleedOn)}
            className={`flex items-center gap-1 whitespace-nowrap rounded-control border px-2 py-1 text-xs disabled:opacity-40 ${
              bleedOn
                ? "border-ink bg-ink text-paper"
                : "border-line bg-paper text-muted hover:text-ink"
            }`}
          >
            <span>Speaker bleed</span>
            <span aria-hidden="true" className="text-xs font-medium">
              {bleedOn ? "On" : "Off"}
            </span>
          </button>
        ) : null}

        {isRecording ? null : (
          <button
            type="button"
            disabled={!activeMeeting || isEnhancing}
            onClick={() => activeMeeting && void enhanceNotes(activeMeeting.id)}
            className="whitespace-nowrap rounded-control border border-line bg-paper px-2.5 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
          >
            {isEnhancing ? "Enhancing…" : "Enhance notes"}
          </button>
        )}

        <button
          type="button"
          role="switch"
          aria-checked={isLocalOnly}
          disabled={!settings || isRecording}
          title={
            isRecording
              ? "Cannot change privacy mode while recording"
              : isLocalOnly
                ? "Local-Only mode is on"
                : "Turn on Local-Only mode"
          }
          onClick={() => void togglePrivacyMode()}
          className={`flex items-center gap-1 whitespace-nowrap rounded-control border px-2 py-1 text-xs disabled:opacity-40 ${
            isLocalOnly
              ? "border-ink bg-ink text-paper"
              : "border-line bg-paper text-muted hover:text-ink"
          }`}
        >
          <span>Local-Only</span>
          <span aria-hidden="true" className="text-xs font-medium">
            {isLocalOnly ? "On" : "Off"}
          </span>
        </button>

        <button
          type="button"
          aria-pressed={transcriptOpen}
          disabled={!activeMeeting}
          onClick={toggleTranscript}
          className={`whitespace-nowrap rounded-control border border-line px-2 py-1 text-xs disabled:opacity-40 ${
            transcriptOpen ? "bg-rail text-ink" : "bg-paper text-muted hover:text-ink"
          }`}
        >
          Transcript
        </button>

        <button
          type="button"
          aria-pressed={activeRail === "memory"}
          onClick={toggleMemory}
          className={`whitespace-nowrap rounded-control border border-line px-2 py-1 text-xs ${
            activeRail === "memory" ? "bg-rail text-ink" : "bg-paper text-muted hover:text-ink"
          }`}
        >
          Memory
        </button>

        <button
          type="button"
          aria-pressed={activeRail === "copilot"}
          onClick={toggleCopilot}
          className={`whitespace-nowrap rounded-control border border-line px-2 py-1 text-xs ${
            activeRail === "copilot" ? "bg-rail text-ink" : "bg-paper text-muted hover:text-ink"
          }`}
        >
          Co-Pilot
        </button>
      </div>
    </header>
  );
}
