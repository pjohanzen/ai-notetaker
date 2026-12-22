import { useState } from "react";
import type { SecretId } from "../types/ipc";

interface SecretRowProps {
  label: string;
  id: SecretId;
  saved: boolean;
  helper?: string;
  onSave: (id: SecretId, value: string | null) => Promise<boolean>;
}

export function SecretRow({ label, id, saved, helper, onSave }: SecretRowProps) {
  const [editing, setEditing] = useState(!saved);
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);

  const handleSave = async () => {
    const trimmed = draft.trim();
    if (!trimmed) return;
    setBusy(true);
    try {
      const ok = await onSave(id, trimmed);
      if (ok) {
        setDraft("");
        setEditing(false);
      }
    } finally {
      setBusy(false);
    }
  };

  const handleRemove = async () => {
    setBusy(true);
    try {
      const ok = await onSave(id, null);
      if (ok) {
        setDraft("");
        setEditing(true);
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-1.5">
      <div className="flex items-center justify-between gap-2">
        <label htmlFor={`secret-${id}`} className="text-xs font-medium text-ink">
          {label}
        </label>
        {saved && !editing ? (
          <div className="flex items-center gap-2 text-xs">
            <span className="text-muted">Saved</span>
            <button
              type="button"
              onClick={() => setEditing(true)}
              className="rounded-control border border-line bg-paper px-2 py-0.5 text-ink hover:bg-rail"
            >
              Replace
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => void handleRemove()}
              className="rounded-control border border-line bg-paper px-2 py-0.5 text-record hover:bg-rail disabled:opacity-50"
            >
              Remove
            </button>
          </div>
        ) : null}
      </div>

      {editing ? (
        <div className="flex gap-2">
          <input
            id={`secret-${id}`}
            type="password"
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            placeholder="Paste key"
            autoComplete="off"
            spellCheck={false}
            className="min-w-0 flex-1 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
          />
          <button
            type="button"
            disabled={busy || draft.trim().length === 0}
            onClick={() => void handleSave()}
            className="rounded-control bg-ink px-3 py-1 text-xs font-medium text-paper hover:opacity-90 disabled:opacity-40"
          >
            Save
          </button>
          {saved ? (
            <button
              type="button"
              onClick={() => {
                setDraft("");
                setEditing(false);
              }}
              className="rounded-control border border-line bg-paper px-2.5 py-1 text-xs text-muted hover:text-ink"
            >
              Cancel
            </button>
          ) : null}
        </div>
      ) : null}

      {helper ? <p className="text-xs text-muted">{helper}</p> : null}
    </div>
  );
}
