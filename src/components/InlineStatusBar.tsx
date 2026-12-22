import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore } from "../stores/appStore";
import { useModelStore } from "../stores/modelStore";
import { useRecordingStore } from "../stores/recordingStore";

function formatStartsIn(startsAt: string): string {
  const startMs = new Date(startsAt).getTime();
  if (Number.isNaN(startMs)) return "starts soon";
  const mins = Math.round((startMs - Date.now()) / 60_000);
  if (mins <= 0) return "is starting now";
  if (mins === 1) return "starts in 1 minute";
  return `starts in ${mins} minutes`;
}

export function InlineStatusBar() {
  const noticeError = useAppStore((s) => s.noticeError);
  const dismissNoticeError = useAppStore((s) => s.dismissNoticeError);
  const insightWarning = useAppStore((s) => s.insightWarning);
  const dismissInsightWarning = useAppStore((s) => s.dismissInsightWarning);
  const secretsStatus = useAppStore((s) => s.secretsStatus);
  const settings = useAppStore((s) => s.settings);
  const openSettings = useAppStore((s) => s.openSettings);
  const startRecording = useAppStore((s) => s.startRecording);
  const bootstrapped = useAppStore((s) => s.bootstrapped);

  const models = useModelStore((s) => s.models);
  const warnings = useRecordingStore((s) => s.warnings);
  const clearWarnings = useRecordingStore((s) => s.clearWarnings);
  const isRecording = useRecordingStore((s) => s.meetingId !== null);

  const readyBrief = useAgendaStore((s) => s.readyBrief);
  const openReadyBrief = useAgendaStore((s) => s.openReadyBrief);
  const dismissReadyBrief = useAgendaStore((s) => s.dismissReadyBrief);

  const isLocalOnly = settings?.privacy_mode === "local_only";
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
    !insightWarning &&
    warnings.length === 0 &&
    !missingDeepgram &&
    !missingLocalModel &&
    !readyBrief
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

      {readyBrief ? (
        <div className="flex items-center justify-between gap-3 py-0.5 text-ink" role="status">
          <span>
            {readyBrief.event.title} {formatStartsIn(readyBrief.event.starts_at)}
          </span>
          <div className="flex shrink-0 items-center gap-1.5">
            <button
              type="button"
              onClick={openReadyBrief}
              className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-raised"
            >
              Open brief
            </button>
            {!isRecording ? (
              <button
                type="button"
                onClick={() => void startRecording(null, readyBrief.event.id)}
                className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-raised"
              >
                Start meeting
              </button>
            ) : null}
            <button
              type="button"
              onClick={dismissReadyBrief}
              className="rounded-control px-1.5 py-0.5 text-muted hover:text-ink"
            >
              Dismiss
            </button>
          </div>
        </div>
      ) : null}

      {missingDeepgram ? (
        <div className="flex items-center justify-between gap-3 py-0.5 text-muted" role="status">
          <span>Recording works, but transcription is off until you add a Deepgram key.</span>
          <button
            type="button"
            onClick={() => openSettings("transcription")}
            className="shrink-0 rounded-control border border-line bg-paper px-2 py-0.5 text-ink hover:bg-raised"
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
            className="shrink-0 rounded-control border border-line bg-paper px-2 py-0.5 text-ink hover:bg-raised"
          >
            Open Settings
          </button>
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
