import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  bindAnchor,
  handleNotesEnter,
  lineIndexAtOffset,
  maybeBindNewBullet,
  remapAnchors,
} from "../lib/anchors";
import { getLatestElapsedMs } from "../lib/levelBus";
import { formatTimestamp } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { usePlayerStore } from "../stores/playerStore";
import { useRecordingStore } from "../stores/recordingStore";
import type { AnchorDraft } from "../types/ipc";

interface Snapshot {
  text: string;
  anchors: AnchorDraft[];
  selectionStart: number;
  selectionEnd: number;
}

const DEFAULT_LINE_HEIGHT_PX = 26;
const MAX_HISTORY = 100;

export function NotesEditor() {
  const activeMeetingId = useAppStore((s) => s.activeMeetingId);
  const rawNotes = useAppStore((s) => s.rawNotes);
  const anchors = useAppStore((s) => s.anchors);
  const notesReloads = useAppStore((s) => s.notesReloads);
  const saveStatus = useAppStore((s) => s.saveStatus);
  const saveError = useAppStore((s) => s.saveError);
  const updateRawNotes = useAppStore((s) => s.updateRawNotes);
  const announce = useAppStore((s) => s.announce);
  const playFrom = usePlayerStore((s) => s.playFrom);

  // Boolean subscription only: neither live transcript segments, level events, nor the
  // 1 Hz elapsed timer cause NotesEditor to re-render.
  const isRecordingThisMeeting = useRecordingStore(
    (s) => s.meetingId !== null && s.meetingId === activeMeetingId,
  );

  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const mirrorRef = useRef<HTMLDivElement>(null);
  const gutterInnerRef = useRef<HTMLDivElement>(null);
  const pendingSelectionRef = useRef<{ start: number; end: number } | null>(null);
  const selectionRef = useRef({ start: 0, end: 0 });

  const undoStackRef = useRef<Snapshot[]>([]);
  const redoStackRef = useRef<Snapshot[]>([]);
  const lastSnapshotTimeRef = useRef<number>(0);

  const [lineHeights, setLineHeights] = useState<number[]>([]);

  const lines = useMemo(() => rawNotes.split("\n"), [rawNotes]);
  const anchorByLine = useMemo(() => {
    const map = new Map<number, number>();
    for (const anchor of anchors) {
      map.set(anchor.line_index, anchor.timestamp_ms);
    }
    return map;
  }, [anchors]);

  // Reset undo history when switching meetings.
  useEffect(() => {
    undoStackRef.current = [];
    redoStackRef.current = [];
    lastSnapshotTimeRef.current = 0;
    if (gutterInnerRef.current) {
      gutterInnerRef.current.style.transform = "translateY(0px)";
    }
  }, [activeMeetingId]);

  // Text from disk replaced the text here. Undo must not bring back what it replaced, and the
  // cursor stays where it was: setting a textarea's value moves it to the end.
  useLayoutEffect(() => {
    undoStackRef.current = [];
    redoStackRef.current = [];
    lastSnapshotTimeRef.current = 0;
    const textarea = textareaRef.current;
    if (textarea && document.activeElement === textarea) {
      textarea.setSelectionRange(selectionRef.current.start, selectionRef.current.end);
    }
  }, [notesReloads]);

  // Apply cursor position queued by programmatic edits (Enter continuation, Undo/Redo).
  useLayoutEffect(() => {
    const pending = pendingSelectionRef.current;
    const textarea = textareaRef.current;
    if (pending && textarea) {
      textarea.setSelectionRange(pending.start, pending.end);
      pendingSelectionRef.current = null;
    }
  }, [rawNotes]);

  const measureLines = useCallback(() => {
    const mirror = mirrorRef.current;
    const textarea = textareaRef.current;
    if (!mirror || !textarea) return;

    const width = textarea.clientWidth;
    if (width > 0) {
      mirror.style.width = `${width}px`;
    }

    const nextHeights: number[] = [];
    const children = mirror.children;
    for (let i = 0; i < children.length; i++) {
      const child = children[i] as HTMLElement | undefined;
      const height = child ? Math.ceil(child.getBoundingClientRect().height) : DEFAULT_LINE_HEIGHT_PX;
      nextHeights.push(height > 0 ? height : DEFAULT_LINE_HEIGHT_PX);
    }

    setLineHeights((prev) => {
      if (prev.length === nextHeights.length && prev.every((v, i) => v === nextHeights[i])) {
        return prev;
      }
      return nextHeights;
    });
  }, []);

  useLayoutEffect(() => {
    measureLines();
  }, [rawNotes, measureLines]);

  useEffect(() => {
    const textarea = textareaRef.current;
    if (!textarea || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => measureLines());
    observer.observe(textarea);
    return () => observer.disconnect();
  }, [measureLines]);

  const pushUndo = useCallback(
    (force: boolean, selectionStart: number, selectionEnd: number) => {
      const now = Date.now();
      if (!force && now - lastSnapshotTimeRef.current < 450 && undoStackRef.current.length > 0) {
        return;
      }
      undoStackRef.current.push({
        text: rawNotes,
        anchors,
        selectionStart,
        selectionEnd,
      });
      if (undoStackRef.current.length > MAX_HISTORY) {
        undoStackRef.current.shift();
      }
      redoStackRef.current = [];
      lastSnapshotTimeRef.current = now;
    },
    [rawNotes, anchors],
  );

  const handleChange = (e: React.ChangeEvent<HTMLTextAreaElement>) => {
    const nextText = e.target.value;
    const selStart = e.target.selectionStart ?? nextText.length;
    const selEnd = e.target.selectionEnd ?? selStart;

    pushUndo(false, selStart, selEnd);

    let nextAnchors = remapAnchors(rawNotes, nextText, anchors);
    if (isRecordingThisMeeting) {
      nextAnchors = maybeBindNewBullet(
        rawNotes,
        nextText,
        selStart,
        nextAnchors,
        getLatestElapsedMs(),
      );
    }

    updateRawNotes(nextText, nextAnchors);
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    const textarea = e.currentTarget;
    const selStart = textarea.selectionStart ?? 0;
    const selEnd = textarea.selectionEnd ?? selStart;
    const mod = e.metaKey || e.ctrlKey;

    // Undo / Redo preserving exact anchor snapshots.
    if (mod && e.key.toLowerCase() === "z") {
      if (e.shiftKey) {
        const nextSnap = redoStackRef.current.pop();
        if (nextSnap) {
          e.preventDefault();
          undoStackRef.current.push({
            text: rawNotes,
            anchors,
            selectionStart: selStart,
            selectionEnd: selEnd,
          });
          pendingSelectionRef.current = {
            start: nextSnap.selectionStart,
            end: nextSnap.selectionEnd,
          };
          updateRawNotes(nextSnap.text, nextSnap.anchors);
        }
      } else {
        const prevSnap = undoStackRef.current.pop();
        if (prevSnap) {
          e.preventDefault();
          redoStackRef.current.push({
            text: rawNotes,
            anchors,
            selectionStart: selStart,
            selectionEnd: selEnd,
          });
          pendingSelectionRef.current = {
            start: prevSnap.selectionStart,
            end: prevSnap.selectionEnd,
          };
          updateRawNotes(prevSnap.text, prevSnap.anchors);
        }
      }
      return;
    }

    // Cmd+Shift+M binds or rebinds the line at the cursor to current recording time.
    if (mod && e.shiftKey && e.key.toLowerCase() === "m") {
      if (!isRecordingThisMeeting) return;
      e.preventDefault();
      pushUndo(true, selStart, selEnd);
      const lineIndex = lineIndexAtOffset(rawNotes, selStart);
      const elapsedMs = getLatestElapsedMs();
      const nextAnchors = bindAnchor(anchors, lineIndex, elapsedMs);
      updateRawNotes(rawNotes, nextAnchors);
      announce(`Marked line at ${formatTimestamp(elapsedMs)}`);
      return;
    }

    // Bullet continuation and anchor binding on Enter.
    if (e.key === "Enter" && !e.shiftKey && !mod && !e.altKey) {
      const result = handleNotesEnter(
        rawNotes,
        selStart,
        selEnd,
        anchors,
        isRecordingThisMeeting,
        getLatestElapsedMs(),
      );
      if (result.didHandle) {
        e.preventDefault();
        pushUndo(true, selStart, selEnd);
        pendingSelectionRef.current = {
          start: result.selectionStart,
          end: result.selectionEnd,
        };
        updateRawNotes(result.text, result.anchors);
      }
    }
  };

  const handlePaste = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
    pushUndo(true, e.currentTarget.selectionStart ?? 0, e.currentTarget.selectionEnd ?? 0);
  };

  const handleScroll = (e: React.UIEvent<HTMLTextAreaElement>) => {
    if (gutterInnerRef.current) {
      gutterInnerRef.current.style.transform = `translateY(-${e.currentTarget.scrollTop}px)`;
    }
  };

  if (!activeMeetingId) {
    return null;
  }

  return (
    <div className="relative flex min-h-0 flex-1 flex-col">
      <div className="relative flex min-h-0 flex-1 overflow-hidden">
        {/* Time gutter: anchored lines show their timestamp beside the first visual line. */}
        <div
          aria-label="Note timestamps"
          className="w-16 shrink-0 overflow-hidden bg-paper pt-5 pr-2 text-right select-none"
        >
          <div ref={gutterInnerRef} className="will-change-transform">
            {lines.map((_, lineIndex) => {
              const timestampMs = anchorByLine.get(lineIndex);
              const height = lineHeights[lineIndex] ?? DEFAULT_LINE_HEIGHT_PX;
              return (
                <div
                  key={lineIndex}
                  style={{ height: `${height}px` }}
                  className="flex items-start justify-end"
                >
                  {timestampMs !== undefined ? (
                    <button
                      type="button"
                      onClick={() => playFrom(activeMeetingId, timestampMs, null)}
                      title={`Play from ${formatTimestamp(timestampMs)}`}
                      aria-label={`Play from ${formatTimestamp(timestampMs)}`}
                      className="h-[26px] rounded-control px-1 text-xs leading-[26px] tabular-nums text-others hover:underline"
                    >
                      {formatTimestamp(timestampMs)}
                    </button>
                  ) : null}
                </div>
              );
            })}
          </div>
        </div>

        {/* Editor column with hidden wrapping mirror aligned to textarea width. */}
        <div className="relative min-w-0 flex-1 overflow-hidden">
          <div
            ref={mirrorRef}
            aria-hidden="true"
            className="pointer-events-none invisible absolute top-0 left-0 pt-5 pr-8 pb-16 pl-1 font-notes text-notes whitespace-pre-wrap break-words"
          >
            {lines.map((line, index) => (
              <div key={index} className="min-h-[26px]">
                {line.length > 0 ? line : "\u200b"}
              </div>
            ))}
          </div>

          <textarea
            ref={textareaRef}
            data-notes-editor="true"
            aria-label="My notes"
            value={rawNotes}
            onChange={handleChange}
            onKeyDown={handleKeyDown}
            onPaste={handlePaste}
            onScroll={handleScroll}
            onSelect={(e) => {
              selectionRef.current = {
                start: e.currentTarget.selectionStart,
                end: e.currentTarget.selectionEnd,
              };
            }}
            placeholder={
              isRecordingThisMeeting
                ? "Type notes… Starting a bullet or pressing ⌘⇧M marks the current time."
                : "Write notes here…"
            }
            spellCheck
            className="block h-full w-full resize-none overflow-y-auto bg-transparent pt-5 pr-8 pb-16 pl-1 font-notes text-notes text-ink placeholder:text-muted focus:outline-none"
          />
        </div>
      </div>

      {/* Subtle footer line inside notes pane for save status and shortcut hint. */}
      <div className="flex h-6 shrink-0 items-center justify-between pr-4 pl-17 text-xs text-muted">
        <span>
          {isRecordingThisMeeting ? "New bullets and ⌘⇧M mark the current time." : ""}
        </span>
        <span className={saveStatus === "error" ? "text-record" : undefined} role="status">
          {saveStatus === "saving"
            ? "Saving…"
            : saveStatus === "saved"
              ? "Saved"
              : saveStatus === "error"
                ? saveError || "Could not save"
                : ""}
        </span>
      </div>
    </div>
  );
}
