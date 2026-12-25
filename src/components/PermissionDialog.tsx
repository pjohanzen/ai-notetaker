import type { PrivacyPane } from "../types/ipc";
import { Dialog } from "./Dialog";

interface PermissionDialogProps {
  missing: PrivacyPane[];
  message: string;
  onOpenSettings: (pane: PrivacyPane) => void;
  onRetry: () => void;
  onClose: () => void;
}

const PANE_LABELS: Record<PrivacyPane, { name: string; action: string }> = {
  microphone: {
    name: "Microphone",
    action: "Open Microphone settings",
  },
  system_audio: {
    name: "System audio",
    action: "Open System audio settings",
  },
  calendars: {
    name: "Calendar",
    action: "Open Calendar settings",
  },
  accessibility: {
    name: "Accessibility",
    action: "Open Accessibility settings",
  },
};

export function PermissionDialog({
  missing,
  message,
  onOpenSettings,
  onRetry,
  onClose,
}: PermissionDialogProps) {
  const names = missing.map((p) => PANE_LABELS[p].name).join(" and ");

  return (
    <Dialog
      title={names ? `${names} permission required` : "Recording permission required"}
      description={message}
      onClose={onClose}
    >
      <div className="space-y-2 border-t border-line pt-4">
        {missing.map((pane) => (
          <div key={pane} className="flex items-center justify-between gap-3 py-1">
            <span className="text-sm font-medium text-ink">{PANE_LABELS[pane].name}</span>
            <button
              type="button"
              onClick={() => onOpenSettings(pane)}
              className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail"
            >
              {PANE_LABELS[pane].action}
            </button>
          </div>
        ))}
      </div>

      <div className="mt-5 flex justify-end gap-2">
        <button
          type="button"
          onClick={onClose}
          className="rounded-control border border-line bg-paper px-3 py-1.5 text-sm text-ink hover:bg-rail"
        >
          Not now
        </button>
        <button
          type="button"
          onClick={onRetry}
          className="rounded-control bg-ink px-3 py-1.5 text-sm font-medium text-paper hover:opacity-90"
        >
          Try again
        </button>
      </div>
    </Dialog>
  );
}
