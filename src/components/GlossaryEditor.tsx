import { useEffect, useState } from "react";
import { formatAppError } from "../lib/errors";
import { useAppStore } from "../stores/appStore";
import {
  api,
  GLOSSARY_HINT_MAX_CHARS,
  GLOSSARY_MAX_TERMS,
  GLOSSARY_TERM_MAX_CHARS,
  type GlossaryDraft,
  type GlossaryTerm,
} from "../types/ipc";

const SMALL_BUTTON =
  "rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40";
const FIELD =
  "w-full min-w-0 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted disabled:opacity-40";

function toDraft(term: string, hint: string): GlossaryDraft {
  const trimmedHint = hint.trim();
  return { term: term.trim(), hint: trimmedHint ? trimmedHint : null };
}

/**
 * Sits inside the Settings form, so it has no form of its own: Enter is caught here, and nothing
 * in it submits Settings. Each change is saved at once.
 */
export function GlossaryEditor() {
  const announce = useAppStore((s) => s.announce);
  const [terms, setTerms] = useState<GlossaryTerm[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [termDraft, setTermDraft] = useState("");
  const [hintDraft, setHintDraft] = useState("");
  const [adding, setAdding] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editTerm, setEditTerm] = useState("");
  const [editHint, setEditHint] = useState("");

  useEffect(() => {
    let current = true;
    api
      .listGlossary()
      .then((list) => {
        if (current && Array.isArray(list)) setTerms(list);
      })
      .catch((err) => {
        if (current) setError(formatAppError(err, "Could not load your vocabulary").message);
      });
    return () => {
      current = false;
    };
  }, []);

  const full = terms.length >= GLOSSARY_MAX_TERMS;

  const add = async () => {
    const draft = toDraft(termDraft, hintDraft);
    if (adding || full || !draft.term) return;
    setAdding(true);
    setError(null);
    try {
      const created = await api.addGlossaryTerm(draft);
      setTerms((list) => [...list, created]);
      setTermDraft("");
      setHintDraft("");
      announce(`Added ${created.term}`);
    } catch (err) {
      setError(formatAppError(err, "Could not add the term").message);
    } finally {
      setAdding(false);
    }
  };

  const saveEdit = async (id: string) => {
    const draft = toDraft(editTerm, editHint);
    if (!draft.term) return;
    setError(null);
    try {
      const updated = await api.updateGlossaryTerm(id, draft);
      setTerms((list) => list.map((t) => (t.id === id ? updated : t)));
      setEditingId(null);
    } catch (err) {
      setError(formatAppError(err, "Could not save the term").message);
    }
  };

  const remove = async (item: GlossaryTerm) => {
    setError(null);
    try {
      await api.deleteGlossaryTerm(item.id);
      setTerms((list) => list.filter((t) => t.id !== item.id));
      announce(`Deleted ${item.term}`);
    } catch (err) {
      setError(formatAppError(err, "Could not delete the term").message);
    }
  };

  /** Enter acts here instead of saving Settings; Escape leaves the edit, not the dialog. */
  const keys = (onEnter: () => void, onEscape?: () => void) => (e: React.KeyboardEvent) => {
    if (e.key === "Enter") {
      e.preventDefault();
      onEnter();
    } else if (e.key === "Escape" && onEscape) {
      e.preventDefault();
      e.stopPropagation();
      onEscape();
    }
  };

  return (
    <div className="space-y-3">
      {terms.length > 0 ? (
        <ul className="space-y-2">
          {terms.map((item) =>
            editingId === item.id ? (
              <li key={item.id} className="space-y-2 rounded-control border border-line bg-paper p-3">
                <input
                  type="text"
                  aria-label="Term"
                  autoFocus
                  value={editTerm}
                  maxLength={GLOSSARY_TERM_MAX_CHARS}
                  onChange={(e) => setEditTerm(e.target.value)}
                  onKeyDown={keys(() => void saveEdit(item.id), () => setEditingId(null))}
                  className={FIELD}
                />
                <input
                  type="text"
                  aria-label="Meaning or sound"
                  value={editHint}
                  maxLength={GLOSSARY_HINT_MAX_CHARS}
                  onChange={(e) => setEditHint(e.target.value)}
                  onKeyDown={keys(() => void saveEdit(item.id), () => setEditingId(null))}
                  className={FIELD}
                />
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    disabled={!editTerm.trim()}
                    onClick={() => void saveEdit(item.id)}
                    className={SMALL_BUTTON}
                  >
                    Save
                  </button>
                  <button type="button" onClick={() => setEditingId(null)} className={SMALL_BUTTON}>
                    Cancel
                  </button>
                </div>
              </li>
            ) : (
              <li
                key={item.id}
                className="flex items-start justify-between gap-2 rounded-control border border-line bg-paper p-3"
              >
                <div className="min-w-0 space-y-0.5">
                  <p className="break-words text-sm font-medium text-ink">{item.term}</p>
                  {item.hint ? <p className="break-words text-xs text-muted">{item.hint}</p> : null}
                </div>
                <div className="flex shrink-0 items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() => {
                      setEditingId(item.id);
                      setEditTerm(item.term);
                      setEditHint(item.hint ?? "");
                    }}
                    className={SMALL_BUTTON}
                  >
                    Edit
                  </button>
                  <button
                    type="button"
                    onClick={() => void remove(item)}
                    className={`${SMALL_BUTTON} text-record`}
                  >
                    Delete
                  </button>
                </div>
              </li>
            ),
          )}
        </ul>
      ) : null}

      <div className="space-y-2">
        <div className="space-y-1">
          <label htmlFor="glossary-term" className="block text-xs font-medium text-ink">
            Name or term
          </label>
          <input
            id="glossary-term"
            type="text"
            value={termDraft}
            disabled={full}
            maxLength={GLOSSARY_TERM_MAX_CHARS}
            onChange={(e) => setTermDraft(e.target.value)}
            onKeyDown={keys(() => void add())}
            className={FIELD}
          />
        </div>
        <div className="space-y-1">
          <label htmlFor="glossary-hint" className="block text-xs font-medium text-ink">
            What it means or how it sounds (optional)
          </label>
          <input
            id="glossary-hint"
            type="text"
            value={hintDraft}
            disabled={full}
            maxLength={GLOSSARY_HINT_MAX_CHARS}
            onChange={(e) => setHintDraft(e.target.value)}
            onKeyDown={keys(() => void add())}
            className={FIELD}
          />
        </div>
        <button
          type="button"
          disabled={full || adding || !termDraft.trim()}
          onClick={() => void add()}
          className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
        >
          {adding ? "Adding…" : "Add"}
        </button>
        {full ? (
          <p className="text-xs text-muted">
            The list holds {GLOSSARY_MAX_TERMS} terms at most. Delete one to add another.
          </p>
        ) : null}
      </div>

      {error ? (
        <p className="text-xs text-record" role="alert">
          {error}
        </p>
      ) : null}
    </div>
  );
}
