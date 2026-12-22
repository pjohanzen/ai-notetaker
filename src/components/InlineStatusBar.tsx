import { useAppStore } from "../stores/appStore";
import { useRecordingStore } from "../stores/recordingStore";

export function InlineStatusBar() {
  const noticeError = useAppStore((s) => s.noticeError);
  const dismissNoticeError = useAppStore((s) => s.dismissNoticeError);
  const secretsStatus = useAppStore((s) => s.secretsStatus);
  const setSettingsOpen = useAppStore((s) => s.setSettingsOpen);
  const bootstrapped = useAppStore((s) => s.bootstrapped);
  const warnings = useRecordingStore((s) => s.warnings);
  const clearWarnings = useRecordingStore((s) => s.clearWarnings);

  const missingDeepgram = bootstrapped && secretsStatus !== null && !secretsStatus.deepgram;

  if (!noticeError && warnings.length === 0 && !missingDeepgram) {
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

      {missingDeepgram ? (
        <div className="flex items-center justify-between gap-3 py-0.5 text-muted" role="status">
          <span>Recording works, but transcription is off until you add a Deepgram key.</span>
          <button
            type="button"
            onClick={() => setSettingsOpen(true)}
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
