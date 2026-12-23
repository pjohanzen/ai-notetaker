import { useState } from "react";
import { formatTimestamp } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { useMemoryStore } from "../stores/memoryStore";
import { usePlayerStore } from "../stores/playerStore";
import type { Commitment } from "../types/ipc";

export function CommitmentsTab() {
  const activeMeetingId = useAppStore((s) => s.activeMeetingId);
  const setConfirmDialog = useAppStore((s) => s.setConfirmDialog);
  const playFrom = usePlayerStore((s) => s.playFrom);

  const commitments = useMemoryStore((s) => s.meetingCommitments);
  const loading = useMemoryStore((s) => s.loadingCommitments);
  const error = useMemoryStore((s) => s.commitmentError);
  const createCommitment = useMemoryStore((s) => s.createCommitment);
  const updateCommitment = useMemoryStore((s) => s.updateCommitment);
  const toggleCommitmentStatus = useMemoryStore((s) => s.toggleCommitmentStatus);
  const deleteCommitment = useMemoryStore((s) => s.deleteCommitment);

  const [newText, setNewText] = useState("");
  const [newOwner, setNewOwner] = useState("");
  const [newDue, setNewDue] = useState("");
  const [adding, setAdding] = useState(false);

  const [editingId, setEditingId] = useState<string | null>(null);
  const [editText, setEditText] = useState("");
  const [editOwner, setEditOwner] = useState("");
  const [editDue, setEditDue] = useState("");
  const [editTimestampMs, setEditTimestampMs] = useState<number | null>(null);

  if (!activeMeetingId) return null;

  const handleAdd = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = newText.trim();
    if (!trimmed) return;
    setAdding(true);
    try {
      const ok = await createCommitment(activeMeetingId, {
        text: trimmed,
        owner: newOwner.trim() || null,
        due_hint: newDue.trim() || null,
        timestamp_ms: null,
      });
      if (ok) {
        setNewText("");
        setNewOwner("");
        setNewDue("");
      }
    } finally {
      setAdding(false);
    }
  };

  const beginEdit = (item: Commitment) => {
    setEditingId(item.id);
    setEditText(item.text);
    setEditOwner(item.owner ?? "");
    setEditDue(item.due_hint ?? "");
    setEditTimestampMs(item.timestamp_ms);
  };

  const commitEdit = async (e: React.FormEvent, id: string) => {
    e.preventDefault();
    const trimmed = editText.trim();
    if (!trimmed) return;
    const ok = await updateCommitment(id, {
      text: trimmed,
      owner: editOwner.trim() || null,
      due_hint: editDue.trim() || null,
      timestamp_ms: editTimestampMs,
    });
    if (ok) {
      setEditingId(null);
    }
  };

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-6 py-5 lg:px-16">
      <div className="max-w-2xl space-y-5">
        {error ? (
          <p className="text-xs text-record" role="alert">
            {error}
          </p>
        ) : null}

        {loading && commitments.length === 0 ? (
          <p className="text-xs text-muted">Loading commitments…</p>
        ) : commitments.length === 0 ? (
          <p className="text-xs text-muted">
            No commitments yet. Enhance the notes to find them, or add one.
          </p>
        ) : (
          <ul className="space-y-2">
            {commitments.map((item) => {
              const isDone = item.status === "done";
              const isEditing = editingId === item.id;

              return (
                <li
                  key={item.id}
                  className="rounded-control border border-line bg-paper px-3 py-2"
                >
                  {isEditing ? (
                    <form
                      onSubmit={(e) => void commitEdit(e, item.id)}
                      className="space-y-2"
                    >
                      <label htmlFor={`edit-text-${item.id}`} className="sr-only">
                        Commitment text
                      </label>
                      <input
                        id={`edit-text-${item.id}`}
                        type="text"
                        value={editText}
                        autoFocus
                        onChange={(e) => setEditText(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Escape") setEditingId(null);
                        }}
                        className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink"
                      />
                      <div className="flex flex-wrap items-center gap-2">
                        <label htmlFor={`edit-owner-${item.id}`} className="sr-only">
                          Owner
                        </label>
                        <input
                          id={`edit-owner-${item.id}`}
                          type="text"
                          value={editOwner}
                          onChange={(e) => setEditOwner(e.target.value)}
                          placeholder="Owner"
                          className="w-36 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
                        />
                        <label htmlFor={`edit-due-${item.id}`} className="sr-only">
                          Due hint
                        </label>
                        <input
                          id={`edit-due-${item.id}`}
                          type="text"
                          value={editDue}
                          onChange={(e) => setEditDue(e.target.value)}
                          placeholder="Due"
                          className="w-36 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
                        />
                        <div className="ml-auto flex gap-1.5">
                          <button
                            type="submit"
                            disabled={!editText.trim()}
                            className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
                          >
                            Save
                          </button>
                          <button
                            type="button"
                            onClick={() => setEditingId(null)}
                            className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                          >
                            Cancel
                          </button>
                        </div>
                      </div>
                    </form>
                  ) : (
                    <div className="flex items-start gap-2.5">
                      <input
                        id={`commitment-${item.id}`}
                        type="checkbox"
                        checked={isDone}
                        onChange={() => void toggleCommitmentStatus(item)}
                        className="mt-1 shrink-0"
                      />
                      <div className="min-w-0 flex-1 space-y-0.5">
                        <label
                          htmlFor={`commitment-${item.id}`}
                          className={`block font-notes text-sm ${
                            isDone ? "text-muted line-through" : "text-ink"
                          }`}
                        >
                          {item.text}
                        </label>
                        <div className="flex flex-wrap items-center gap-2 text-xs text-muted">
                          {item.owner ? <span>{item.owner}</span> : null}
                          {item.due_hint ? <span>Due: {item.due_hint}</span> : null}
                          {item.timestamp_ms !== null ? (
                            <button
                              type="button"
                              onClick={() => playFrom(activeMeetingId, item.timestamp_ms!, null)}
                              aria-label={`Play from ${formatTimestamp(item.timestamp_ms)}`}
                              className="rounded-control px-1 tabular-nums text-others hover:underline"
                            >
                              {formatTimestamp(item.timestamp_ms)}
                            </button>
                          ) : null}
                        </div>
                      </div>
                      <div className="flex shrink-0 items-center gap-1.5">
                        <button
                          type="button"
                          onClick={() => beginEdit(item)}
                          className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                        >
                          Edit
                        </button>
                        <button
                          type="button"
                          onClick={() =>
                            setConfirmDialog({
                              title: "Delete this commitment?",
                              body: item.text,
                              confirmLabel: "Delete commitment",
                              onConfirm: async () => {
                                await deleteCommitment(item.id);
                              },
                            })
                          }
                          className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-record hover:bg-rail"
                        >
                          Delete
                        </button>
                      </div>
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        )}

        <form
          onSubmit={(e) => void handleAdd(e)}
          className="space-y-2 border-t border-line pt-4"
        >
          <label htmlFor="new-commitment-text" className="block text-xs font-medium text-ink">
            Add commitment
          </label>
          <input
            id="new-commitment-text"
            type="text"
            value={newText}
            onChange={(e) => setNewText(e.target.value)}
            placeholder="What needs to happen?"
            className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
          />
          <div className="flex flex-wrap items-center gap-2">
            <label htmlFor="new-commitment-owner" className="sr-only">
              Owner
            </label>
            <input
              id="new-commitment-owner"
              type="text"
              value={newOwner}
              onChange={(e) => setNewOwner(e.target.value)}
              placeholder="Owner (optional)"
              className="w-40 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
            />
            <label htmlFor="new-commitment-due" className="sr-only">
              Due hint
            </label>
            <input
              id="new-commitment-due"
              type="text"
              value={newDue}
              onChange={(e) => setNewDue(e.target.value)}
              placeholder="Due (optional)"
              className="w-40 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
            />
            <button
              type="submit"
              disabled={adding || !newText.trim()}
              className="ml-auto rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
            >
              {adding ? "Adding…" : "Add"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
