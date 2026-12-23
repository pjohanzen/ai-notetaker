import { useEffect, useState } from "react";
import { getLatestElapsedMs } from "../lib/levelBus";
import { formatTimestamp } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { agendaOwnerKey, useCopilotStore } from "../stores/copilotStore";
import {
  AGENDA_ITEM_MAX_CHARS,
  type AgendaItem,
  type AgendaOwner,
  type AgendaSuggestion,
} from "../types/ipc";

const EMPTY_ITEMS: AgendaItem[] = [];

interface AgendaListProps {
  owner: AgendaOwner;
  isRecordingMeeting?: boolean;
  suggestions?: Record<string, AgendaSuggestion>;
}

export function AgendaList({
  owner,
  isRecordingMeeting = false,
  suggestions,
}: AgendaListProps) {
  const ownerKey = agendaOwnerKey(owner);
  const items = useCopilotStore((s) => s.agendaByOwner[ownerKey] ?? EMPTY_ITEMS);
  const loading = useCopilotStore((s) => s.loadingAgendaByOwner[ownerKey] ?? false);
  const agendaError = useCopilotStore((s) => s.agendaError);
  const loadAgenda = useCopilotStore((s) => s.loadAgenda);
  const addAgendaItem = useCopilotStore((s) => s.addAgendaItem);
  const updateAgendaItem = useCopilotStore((s) => s.updateAgendaItem);
  const setAgendaItemChecked = useCopilotStore((s) => s.setAgendaItemChecked);
  const deleteAgendaItem = useCopilotStore((s) => s.deleteAgendaItem);
  const dismissSuggestion = useCopilotStore((s) => s.dismissSuggestion);
  const setConfirmDialog = useAppStore((s) => s.setConfirmDialog);

  const [newText, setNewText] = useState("");
  const [adding, setAdding] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editText, setEditText] = useState("");

  useEffect(() => {
    void loadAgenda(owner);
    setEditingId(null);
  }, [ownerKey, loadAgenda]);

  const handleAdd = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = newText.trim();
    if (!trimmed || adding) return;
    setAdding(true);
    try {
      const ok = await addAgendaItem(owner, trimmed);
      if (ok) {
        setNewText("");
      }
    } finally {
      setAdding(false);
    }
  };

  const beginEdit = (item: AgendaItem) => {
    setEditingId(item.id);
    setEditText(item.text);
  };

  const commitEdit = async (e: React.FormEvent, id: string) => {
    e.preventDefault();
    const trimmed = editText.trim();
    if (!trimmed) return;
    const ok = await updateAgendaItem(owner, id, trimmed);
    if (ok) {
      setEditingId(null);
    }
  };

  const handleToggle = (item: AgendaItem) => {
    const nextChecked = !item.checked;
    const checkedAtMs = nextChecked && isRecordingMeeting ? getLatestElapsedMs() : null;
    void setAgendaItemChecked(owner, item.id, nextChecked, checkedAtMs);
  };

  return (
    <div className="space-y-2.5">
      {agendaError ? (
        <p className="text-xs text-record" role="alert">
          {agendaError}
        </p>
      ) : null}

      {loading && items.length === 0 ? (
        <p className="text-xs text-muted">Loading agenda…</p>
      ) : items.length === 0 ? (
        <p className="text-xs text-muted">
          No agenda items yet. Items come from the calendar event&apos;s notes, or you can add one
          here.
        </p>
      ) : (
        <ul className="space-y-2">
          {items.map((item) => {
            const isEditing = editingId === item.id;
            const suggestion = !item.checked ? suggestions?.[item.id] : undefined;

            return (
              <li
                key={item.id}
                className="space-y-1.5 rounded-control border border-line bg-paper px-2.5 py-2"
              >
                {isEditing ? (
                  <form
                    onSubmit={(e) => void commitEdit(e, item.id)}
                    className="space-y-1.5"
                  >
                    <label htmlFor={`agenda-edit-${item.id}`} className="sr-only">
                      Edit agenda item
                    </label>
                    <input
                      id={`agenda-edit-${item.id}`}
                      type="text"
                      maxLength={AGENDA_ITEM_MAX_CHARS}
                      value={editText}
                      autoFocus
                      onChange={(e) => setEditText(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Escape") setEditingId(null);
                      }}
                      className="w-full rounded-control border border-line bg-paper px-2 py-1 text-xs text-ink"
                    />
                    <div className="flex justify-end gap-1.5">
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
                  </form>
                ) : (
                  <div className="flex items-start gap-2">
                    <input
                      id={`agenda-item-${ownerKey}-${item.id}`}
                      type="checkbox"
                      checked={item.checked}
                      onChange={() => handleToggle(item)}
                      className="mt-0.5 shrink-0"
                    />
                    <div className="min-w-0 flex-1 space-y-0.5">
                      <label
                        htmlFor={`agenda-item-${ownerKey}-${item.id}`}
                        className={`block font-notes text-xs ${
                          item.checked ? "text-muted line-through" : "text-ink"
                        }`}
                      >
                        {item.text}
                      </label>
                      {item.checked && item.checked_at_ms !== null ? (
                        <p className="text-xs tabular-nums text-muted">
                          Checked at {formatTimestamp(item.checked_at_ms)}
                        </p>
                      ) : null}
                    </div>
                    <div className="flex shrink-0 items-center gap-1">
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
                            title: "Delete agenda item?",
                            body: `This removes "${item.text}" from the agenda.`,
                            confirmLabel: "Delete item",
                            destructive: true,
                            onConfirm: async () => {
                              await deleteAgendaItem(owner, item.id);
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

                {suggestion ? (
                  <div className="space-y-1 border-t border-line pt-1.5 text-xs text-muted">
                    <p className="tabular-nums">
                      Heard at {formatTimestamp(suggestion.timestamp_ms)}
                      {suggestion.matched_terms.length > 0
                        ? `: ${suggestion.matched_terms.join(", ")}`
                        : ""}
                    </p>
                    <div className="flex items-center gap-1.5">
                      <button
                        type="button"
                        onClick={() =>
                          void setAgendaItemChecked(owner, item.id, true, suggestion.timestamp_ms)
                        }
                        className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                      >
                        Check off
                      </button>
                      <button
                        type="button"
                        onClick={() => dismissSuggestion(suggestion.meeting_id, item.id)}
                        className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                      >
                        Dismiss
                      </button>
                    </div>
                  </div>
                ) : null}
              </li>
            );
          })}
        </ul>
      )}

      <form onSubmit={(e) => void handleAdd(e)} className="flex items-center gap-1.5">
        <label htmlFor={`agenda-add-${ownerKey}`} className="sr-only">
          Add agenda item
        </label>
        <input
          id={`agenda-add-${ownerKey}`}
          type="text"
          maxLength={AGENDA_ITEM_MAX_CHARS}
          value={newText}
          onChange={(e) => setNewText(e.target.value)}
          placeholder="Add agenda item…"
          className="min-w-0 flex-1 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
        />
        <button
          type="submit"
          disabled={adding || !newText.trim()}
          className="shrink-0 rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
        >
          {adding ? "Adding…" : "Add"}
        </button>
      </form>
    </div>
  );
}
