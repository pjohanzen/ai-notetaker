import { useEffect, useState } from "react";
import { joinTitle } from "../lib/join";
import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore } from "../stores/appStore";
import { useDetectStore } from "../stores/detectStore";
import { latestInboxFailure, useInboxStore } from "../stores/inboxStore";
import { useModelStore } from "../stores/modelStore";
import { useRecordingStore } from "../stores/recordingStore";
import type { MeetingBrief, MeetingDetection } from "../types/ipc";

const SMALL_BUTTON =
  "rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-raised";

function formatStartsIn(startsAt: string, nowMs: number): string {
  const mins = Math.round((new Date(startsAt).getTime() - nowMs) / 60_000);
  if (Number.isNaN(mins)) return "starts soon";
  if (mins < 0) return "has started";
  if (mins === 0) return "is starting now";
  return `starts in ${mins} ${mins === 1 ? "minute" : "minutes"}`;
}

/** Counts down, and goes away by itself once the meeting is over. */
function ReadyBriefLine({ brief }: { brief: MeetingBrief }) {
  const { event } = brief;
  const isRecording = useRecordingStore((s) => s.meetingId !== null);
  const startRecording = useAppStore((s) => s.startRecording);
  const startPending = useAppStore((s) => s.isRecordingActionPending);
  const openReadyBrief = useAgendaStore((s) => s.openReadyBrief);
  const dismissReadyBrief = useAgendaStore((s) => s.dismissReadyBrief);
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 20_000);
    return () => window.clearInterval(timer);
  }, [event.id]);

  const over = now >= new Date(event.ends_at).getTime();
  useEffect(() => {
    if (over) dismissReadyBrief(event.id);
  }, [over, event.id, dismissReadyBrief]);

  return (
    <div className="flex items-center justify-between gap-3 py-0.5 text-ink">
      <span className="min-w-0 truncate">
        {event.title} {formatStartsIn(event.starts_at, now)}
      </span>
      <div className="flex shrink-0 items-center gap-1.5">
        <button type="button" onClick={openReadyBrief} className={SMALL_BUTTON}>
          Open brief
        </button>
        {isRecording ? null : event.join_service ? (
          <button
            type="button"
            disabled={startPending}
            title={joinTitle(event.join_service)}
            onClick={() => void startRecording(null, event.id, { join: true })}
            className={SMALL_BUTTON}
          >
            Join &amp; Record
          </button>
        ) : (
          <button
            type="button"
            disabled={startPending}
            onClick={() => void startRecording(null, event.id)}
            className={SMALL_BUTTON}
          >
            Start meeting
          </button>
        )}
        <button
          type="button"
          onClick={() => dismissReadyBrief()}
          className="rounded-control px-1.5 py-0.5 text-muted hover:text-ink"
        >
          Dismiss
        </button>
      </div>
    </div>
  );
}

function detectionText(detection: MeetingDetection): string {
  if (detection.event) {
    return `Meeting in progress: ${detection.event.title}`;
  }
  if (detection.app_name) {
    return `Meeting in progress in ${detection.app_name}`;
  }
  return "Meeting in progress";
}

export function InlineStatusBar() {
  const noticeError = useAppStore((s) => s.noticeError);
  const dismissNoticeError = useAppStore((s) => s.dismissNoticeError);
  const externalConflict = useAppStore((s) => s.externalConflict);
  const reloadActiveMeetingFromDisk = useAppStore((s) => s.reloadActiveMeetingFromDisk);
  const keepMyRawNotes = useAppStore((s) => s.keepMyRawNotes);
  const insightWarning = useAppStore((s) => s.insightWarning);
  const dismissInsightWarning = useAppStore((s) => s.dismissInsightWarning);
  const secretsStatus = useAppStore((s) => s.secretsStatus);
  const settings = useAppStore((s) => s.settings);
  const openSettings = useAppStore((s) => s.openSettings);
  const bootstrapped = useAppStore((s) => s.bootstrapped);
  const startRecording = useAppStore((s) => s.startRecording);
  const startPending = useAppStore((s) => s.isRecordingActionPending);
  const vaultStatus = useAppStore((s) => s.vaultStatus);

  const models = useModelStore((s) => s.models);
  const isRecording = useRecordingStore((s) => s.meetingId !== null);
  const warnings = useRecordingStore((s) => s.warnings);
  const clearWarnings = useRecordingStore((s) => s.clearWarnings);

  const readyBrief = useAgendaStore((s) => s.readyBrief);
  const detection = useDetectStore((s) => s.detection);
  const snoozeDetection = useDetectStore((s) => s.snoozeDetection);
  const dismissDetection = useDetectStore((s) => s.dismissDetection);

  const showDetection = detection !== null && !isRecording;

  const inboxStatus = useInboxStore((s) => s.status);
  const dismissedInboxFailure = useInboxStore((s) => s.dismissedFailure);
  const dismissInboxFailure = useInboxStore((s) => s.dismissFailure);
  const inboxFailure = latestInboxFailure(inboxStatus, dismissedInboxFailure);
  // While a recording runs the inbox waits for it, which needs nothing from the person.
  const inboxWaiting =
    inboxStatus?.state === "waiting" && inboxStatus.message && !isRecording
      ? inboxStatus.message
      : null;

  const isLocalOnly = settings?.privacy_mode === "local_only";
  const vaultMissing = vaultStatus?.state === "missing";
  const missingDeepgram =
    bootstrapped && !isLocalOnly && secretsStatus !== null && !secretsStatus.deepgram;

  const chosenWhisper = settings
    ? models.find((m) => m.id === settings.whisper_model)
    : undefined;
  const missingLocalModel =
    bootstrapped &&
    isLocalOnly &&
    models.length > 0 &&
    chosenWhisper !== undefined &&
    chosenWhisper.status.state !== "installed";

  if (
    !noticeError &&
    !externalConflict &&
    !insightWarning &&
    warnings.length === 0 &&
    !missingDeepgram &&
    !missingLocalModel &&
    !readyBrief &&
    !showDetection &&
    !inboxFailure &&
    !inboxWaiting &&
    !vaultMissing
  ) {
    return null;
  }

  return (
    <div className="border-b border-line bg-rail px-4 py-1.5 text-xs">
      {noticeError ? (
        <div className="flex items-center justify-between gap-3 py-0.5 text-record" role="alert">
          <span>{noticeError}</span>
          <button
            type="button"
            onClick={dismissNoticeError}
            className="shrink-0 rounded-control px-1.5 py-0.5 text-muted hover:text-ink"
          >
            Dismiss
          </button>
        </div>
      ) : null}

      {externalConflict ? (
        <div className="flex items-center justify-between gap-3 py-0.5 text-ink" role="status">
          <span className="min-w-0 truncate">
            This meeting&apos;s notes were changed in another app.
          </span>
          <div className="flex shrink-0 items-center gap-1.5">
            <button
              type="button"
              onClick={() => void reloadActiveMeetingFromDisk()}
              className={SMALL_BUTTON}
            >
              Reload
            </button>
            <button
              type="button"
              onClick={() => void keepMyRawNotes()}
              className={SMALL_BUTTON}
            >
              Keep mine
            </button>
          </div>
        </div>
      ) : null}

      {insightWarning ? (
        <div className="flex items-center justify-between gap-3 py-0.5 text-muted" role="status">
          <span>{insightWarning}</span>
          <button
            type="button"
            onClick={dismissInsightWarning}
            className="shrink-0 rounded-control px-1.5 py-0.5 text-muted hover:text-ink"
          >
            Dismiss
          </button>
        </div>
      ) : null}

      {showDetection ? (
        <div
          className="flex items-center justify-between gap-3 py-0.5 text-ink"
          role="status"
        >
          <span className="min-w-0 truncate">{detectionText(detection)}</span>
          <div className="flex shrink-0 items-center gap-1.5">
            <button
              type="button"
              disabled={startPending}
              onClick={() => void startRecording(null, detection.event?.id ?? null)}
              className={SMALL_BUTTON}
            >
              Start recording
            </button>
            <button
              type="button"
              onClick={() => void snoozeDetection(detection.id)}
              className={SMALL_BUTTON}
            >
              Snooze 30 min
            </button>
            <button
              type="button"
              onClick={() => void dismissDetection(detection.id)}
              className="rounded-control px-1.5 py-0.5 text-muted hover:text-ink"
            >
              Dismiss
            </button>
          </div>
        </div>
      ) : null}

      {readyBrief ? <ReadyBriefLine brief={readyBrief} /> : null}

      {vaultMissing ? (
        <div className="flex items-center justify-between gap-3 py-0.5 text-muted" role="status">
          <span>
            Your vault folder is not available. The app keeps looking for it; nothing is lost.
          </span>
        </div>
      ) : null}

      {missingDeepgram ? (
        <div className="flex items-center justify-between gap-3 py-0.5 text-muted" role="status">
          <span>Recording works, but transcription is off until you add a Deepgram key.</span>
          <button
            type="button"
            onClick={() => openSettings("transcription")}
            className={`shrink-0 ${SMALL_BUTTON}`}
          >
            Open Settings
          </button>
        </div>
      ) : null}

      {missingLocalModel ? (
        <div className="flex items-center justify-between gap-3 py-0.5 text-muted" role="status">
          <span>
            Recording works, but there will be no transcript until {chosenWhisper.name} is
            installed.
          </span>
          <button
            type="button"
            onClick={() => openSettings("transcription")}
            className={`shrink-0 ${SMALL_BUTTON}`}
          >
            Open Settings
          </button>
        </div>
      ) : null}

      {inboxFailure ? (
        <div className="flex items-center justify-between gap-3 py-0.5 text-muted" role="status">
          <span className="min-w-0 truncate">
            Could not import {inboxFailure.file_name}
            {inboxFailure.error ? `: ${inboxFailure.error}` : ""}
          </span>
          <button
            type="button"
            onClick={dismissInboxFailure}
            className="shrink-0 rounded-control px-1.5 py-0.5 text-muted hover:text-ink"
          >
            Dismiss
          </button>
        </div>
      ) : null}

      {inboxWaiting ? (
        <div className="flex items-center justify-between gap-3 py-0.5 text-muted" role="status">
          <span className="min-w-0 truncate">{inboxWaiting}</span>
          {/(key|model)/i.test(inboxWaiting) ? (
            <button
              type="button"
              onClick={() => openSettings("transcription")}
              className={`shrink-0 ${SMALL_BUTTON}`}
            >
              Open Settings
            </button>
          ) : null}
        </div>
      ) : null}

      {warnings.length > 0 ? (
        <div className="flex items-center justify-between gap-3 py-0.5 text-muted" role="status">
          <span>
            {warnings
              .map((w) => `${w.track === "me" ? "Mic" : "System"}: ${w.message}`)
              .join(" · ")}
          </span>
          <button
            type="button"
            onClick={clearWarnings}
            className="shrink-0 rounded-control px-1.5 py-0.5 text-muted hover:text-ink"
          >
            Dismiss
          </button>
        </div>
      ) : null}
    </div>
  );
}
