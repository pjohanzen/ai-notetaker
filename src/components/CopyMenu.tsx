import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { formatAppError } from "../lib/errors";
import { useAppStore } from "../stores/appStore";
import { api, type NoteSource } from "../types/ipc";

interface CopyMenuProps {
  meetingId: string;
  source: NoteSource;
  disabled?: boolean;
  /** Optional sibling buttons placed on the same row so the choices open beneath the whole row. */
  extraActions?: ReactNode;
}

function fileNameFromPath(path: string): string {
  const parts = path.split(/[/\\]/);
  return parts[parts.length - 1] || path;
}

function sourceKey(source: NoteSource): string {
  return source.kind === "recipe_run" ? `recipe_run:${source.run_id}` : source.kind;
}

export function CopyMenu({ meetingId, source, disabled = false, extraActions }: CopyMenuProps) {
  const announce = useAppStore((s) => s.announce);
  const menuId = useId();
  const moreBtnRef = useRef<HTMLButtonElement>(null);
  const timerRef = useRef<number | null>(null);

  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);
  const [savedName, setSavedName] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [returnFocus, setReturnFocus] = useState(false);

  const key = sourceKey(source);

  useEffect(() => {
    setOpen(false);
    setCopied(false);
    setSavedName(null);
    setError(null);
  }, [meetingId, key]);

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, []);

  // The choice that was used is gone and More was disabled meanwhile, so give focus back after.
  useEffect(() => {
    if (busy || !returnFocus) return;
    setReturnFocus(false);
    if (document.activeElement === document.body) moreBtnRef.current?.focus();
  }, [busy, returnFocus]);

  const flashCopied = () => {
    setCopied(true);
    announce("Copied");
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
    }
    timerRef.current = window.setTimeout(() => {
      setCopied(false);
      timerRef.current = null;
    }, 2000);
  };

  const runCopy = async (format: "rich" | "markdown") => {
    if (busy || disabled) return;
    setOpen(false);
    setBusy(true);
    setError(null);
    setSavedName(null);
    try {
      await api.copyNote(meetingId, source, format);
      flashCopied();
    } catch (err) {
      setError(formatAppError(err, "Could not copy").message);
    } finally {
      setBusy(false);
    }
  };

  const runExport = async () => {
    if (busy || disabled) return;
    setOpen(false);
    setBusy(true);
    setError(null);
    setSavedName(null);
    try {
      const path = await api.exportNote(meetingId, source);
      if (path !== null) {
        const name = fileNameFromPath(path);
        setSavedName(name);
        announce(`Saved ${name}`);
      }
    } catch (err) {
      setError(formatAppError(err, "Could not export").message);
    } finally {
      setBusy(false);
    }
  };

  const handleMenuKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      setOpen(false);
      moreBtnRef.current?.focus();
    }
  };

  const isDisabled = busy || disabled;

  return (
    <div className="space-y-1.5">
      <div className="flex flex-wrap items-center gap-1.5">
        <div className="inline-flex items-center">
          <button
            type="button"
            disabled={isDisabled}
            title="Copy for Google Docs, Slack or Notion"
            onClick={() => void runCopy("rich")}
            className="rounded-l-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
          >
            {copied ? "Copied" : "Copy"}
          </button>
          <button
            ref={moreBtnRef}
            type="button"
            disabled={isDisabled}
            aria-expanded={open}
            aria-controls={menuId}
            aria-label="More copy options"
            onClick={() => setOpen((curr) => !curr)}
            onKeyDown={(e) => {
              if (e.key === "Escape" && open) {
                e.preventDefault();
                e.stopPropagation();
                setOpen(false);
              }
            }}
            className="rounded-r-control border border-l-0 border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
          >
            More
          </button>
        </div>
        {extraActions}
      </div>

      {open ? (
        <div
          id={menuId}
          onKeyDown={handleMenuKeyDown}
          className="space-y-0.5 rounded-control border border-line bg-paper p-1"
        >
          <button
            type="button"
            disabled={isDisabled}
            onClick={() => {
              setReturnFocus(true);
              void runCopy("markdown");
            }}
            className="block w-full rounded-control px-2 py-1 text-left text-xs text-ink hover:bg-rail disabled:opacity-40"
          >
            Copy Markdown
          </button>
          <button
            type="button"
            disabled={isDisabled}
            onClick={() => {
              setReturnFocus(true);
              void runExport();
            }}
            className="block w-full rounded-control px-2 py-1 text-left text-xs text-ink hover:bg-rail disabled:opacity-40"
          >
            Export .md file…
          </button>
        </div>
      ) : null}

      {savedName ? (
        <p className="text-xs text-muted" role="status">
          Saved {savedName}
        </p>
      ) : null}

      {error ? (
        <p className="text-xs text-record" role="alert">
          {error}
        </p>
      ) : null}
    </div>
  );
}
