import { useState } from "react";
import { Dialog } from "./Dialog";

interface ConfirmDialogProps {
  title: string;
  body: string;
  confirmLabel: string;
  destructive?: boolean;
  onConfirm: () => Promise<void>;
  onCancel: () => void;
}

export function ConfirmDialog({
  title,
  body,
  confirmLabel,
  destructive = true,
  onConfirm,
  onCancel,
}: ConfirmDialogProps) {
  const [pending, setPending] = useState(false);

  const handleConfirm = async () => {
    setPending(true);
    try {
      await onConfirm();
      onCancel();
    } finally {
      setPending(false);
    }
  };

  return (
    <Dialog title={title} description={body} onClose={onCancel}>
      <div className="mt-5 flex justify-end gap-2">
        <button
          type="button"
          onClick={onCancel}
          disabled={pending}
          className="rounded-control border border-line bg-paper px-3 py-1.5 text-sm text-ink hover:bg-rail disabled:opacity-50"
        >
          Cancel
        </button>
        <button
          type="button"
          onClick={() => void handleConfirm()}
          disabled={pending}
          className={
            destructive
              ? "rounded-control bg-record px-3 py-1.5 text-sm font-medium text-on-record hover:opacity-90 disabled:opacity-50"
              : "rounded-control bg-ink px-3.5 py-1.5 text-sm font-medium text-paper hover:opacity-90 disabled:opacity-50"
          }
        >
          {pending ? "Working…" : confirmLabel}
        </button>
      </div>
    </Dialog>
  );
}
