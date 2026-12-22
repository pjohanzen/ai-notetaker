import type { AnchorDraft, NoteAnchor } from "../types/ipc";

const BULLET_PREFIX_RE = /^(\s*)([-*+]|(\d+)\.)(\s+)(.*)$/;

export function toAnchorDrafts(anchors: NoteAnchor[]): AnchorDraft[] {
  return normalizeAnchors(
    anchors.map(({ line_index, timestamp_ms }) => ({ line_index, timestamp_ms })),
  );
}

export function normalizeAnchors(anchors: AnchorDraft[]): AnchorDraft[] {
  const byLine = new Map<number, number>();
  for (const anchor of anchors) {
    if (anchor.line_index < 0) continue;
    const line = Math.floor(anchor.line_index);
    const ts = Math.max(0, Math.floor(anchor.timestamp_ms));
    const existing = byLine.get(line);
    if (existing === undefined) {
      byLine.set(line, ts);
    }
  }
  return [...byLine.entries()]
    .sort((a, b) => a[0] - b[0])
    .map(([line_index, timestamp_ms]) => ({ line_index, timestamp_ms }));
}

export function bindAnchor(
  anchors: AnchorDraft[],
  lineIndex: number,
  timestampMs: number,
): AnchorDraft[] {
  const line = Math.max(0, Math.floor(lineIndex));
  const ts = Math.max(0, Math.floor(timestampMs));
  const filtered = anchors.filter((a) => a.line_index !== line);
  filtered.push({ line_index: line, timestamp_ms: ts });
  filtered.sort((a, b) => a.line_index - b.line_index);
  return filtered;
}

export function removeAnchor(anchors: AnchorDraft[], lineIndex: number): AnchorDraft[] {
  const next = anchors.filter((a) => a.line_index !== lineIndex);
  return next.length === anchors.length ? anchors : next;
}

export function anchorsEqual(a: AnchorDraft[], b: AnchorDraft[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    const x = a[i];
    const y = b[i];
    if (!x || !y || x.line_index !== y.line_index || x.timestamp_ms !== y.timestamp_ms) {
      return false;
    }
  }
  return true;
}

export function lineIndexAtOffset(text: string, offset: number): number {
  const clamped = Math.max(0, Math.min(offset, text.length));
  let line = 0;
  for (let i = 0; i < clamped; i++) {
    if (text.charCodeAt(i) === 10) line++;
  }
  return line;
}

export function isBulletLine(line: string): boolean {
  return BULLET_PREFIX_RE.test(line);
}

export function remapAnchors(
  prevText: string,
  nextText: string,
  anchors: AnchorDraft[],
): AnchorDraft[] {
  if (prevText === nextText || anchors.length === 0) {
    return anchors;
  }

  const prevLines = prevText.split("\n");
  const nextLines = nextText.split("\n");
  const prevLen = prevLines.length;
  const nextLen = nextLines.length;
  const minLen = Math.min(prevLen, nextLen);

  let head = 0;
  while (head < minLen && prevLines[head] === nextLines[head]) {
    head++;
  }

  let tail = 0;
  const maxTail = minLen - head;
  while (
    tail < maxTail &&
    prevLines[prevLen - 1 - tail] === nextLines[nextLen - 1 - tail]
  ) {
    tail++;
  }

  const prevChangedEnd = prevLen - tail;
  const nextChangedEnd = nextLen - tail;
  const prevChangedCount = prevChangedEnd - head;
  const nextChangedCount = nextChangedEnd - head;
  const lineDelta = nextLen - prevLen;

  const byLine = new Map<number, number>();

  for (const anchor of anchors) {
    const i = anchor.line_index;
    if (i < 0 || i >= prevLen) continue;

    // Unchanged lines before the edit keep their index.
    if (i < head) {
      if (!byLine.has(i)) byLine.set(i, anchor.timestamp_ms);
      continue;
    }

    // Unchanged lines after the edit shift by the net line delta.
    if (i >= prevChangedEnd) {
      const nextIndex = i + lineDelta;
      if (nextIndex >= 0 && nextIndex < nextLen && !byLine.has(nextIndex)) {
        byLine.set(nextIndex, anchor.timestamp_ms);
      }
      continue;
    }

    // Anchor sits inside the changed line span `[head, prevChangedEnd)`.
    if (prevChangedCount === 1 && nextChangedCount === 1) {
      const oldLine = prevLines[head] ?? "";
      const newLine = nextLines[head] ?? "";
      // Purely clearing a non-empty line drops its anchor.
      if (oldLine.length > 0 && newLine.length === 0) {
        continue;
      }
      if (!byLine.has(head)) {
        byLine.set(head, anchor.timestamp_ms);
      }
      continue;
    }

    // Splitting a single line (e.g., pressing Enter inside a line): keep the
    // anchor on the first half of the split line.
    if (prevChangedCount === 1 && nextChangedCount >= 2) {
      const oldLine = prevLines[head] ?? "";
      const firstNew = nextLines[head] ?? "";
      if (firstNew.length > 0 && oldLine.startsWith(firstNew)) {
        if (!byLine.has(head)) byLine.set(head, anchor.timestamp_ms);
      } else {
        const lastNew = nextLines[nextChangedEnd - 1] ?? "";
        if (lastNew.length > 0 && oldLine.endsWith(lastNew)) {
          const target = nextChangedEnd - 1;
          if (!byLine.has(target)) byLine.set(target, anchor.timestamp_ms);
        }
      }
      continue;
    }

    // Joining two lines (e.g., Backspace at start of line 2): keep the anchor on
    // the joined line if the line's text survived.
    if (prevChangedCount === 2 && nextChangedCount === 1) {
      const oldLine = prevLines[i] ?? "";
      const joined = nextLines[head] ?? "";
      if (
        oldLine.length > 0 &&
        ((i === head && joined.startsWith(oldLine)) ||
          (i === head + 1 && joined.endsWith(oldLine)))
      ) {
        if (!byLine.has(head)) byLine.set(head, anchor.timestamp_ms);
      }
      continue;
    }

    // Otherwise the line was deleted or replaced by a multi-line edit; drop it.
  }

  return [...byLine.entries()]
    .sort((a, b) => a[0] - b[0])
    .map(([line_index, timestamp_ms]) => ({ line_index, timestamp_ms }));
}

export interface EnterResult {
  text: string;
  selectionStart: number;
  selectionEnd: number;
  anchors: AnchorDraft[];
  didHandle: boolean;
}

/**
 * Handles Enter inside the notes `<textarea>`.
 *
 * When recording:
 * - On a non-empty bullet line, continues the bullet prefix on the new line and
 *   binds the new line to `elapsedMs`.
 * - On an empty bullet line (e.g. `- `), clears the bullet marker and drops any
 *   anchor on that empty line.
 * - On a plain non-bullet line, leaves normal Enter behavior to the browser.
 *
 * When not recording, bullet continuation still works without creating anchors.
 */
export function handleNotesEnter(
  text: string,
  selectionStart: number,
  selectionEnd: number,
  anchors: AnchorDraft[],
  isRecording: boolean,
  elapsedMs: number,
): EnterResult {
  const lineStart = text.lastIndexOf("\n", Math.max(0, selectionStart - 1)) + 1;
  const lineEndRaw = text.indexOf("\n", selectionEnd);
  const lineEnd = lineEndRaw === -1 ? text.length : lineEndRaw;
  const currentLine = text.slice(lineStart, lineEnd);
  const currentLineIndex = lineIndexAtOffset(text, selectionStart);
  const match = BULLET_PREFIX_RE.exec(currentLine);

  if (!match) {
    return { text, selectionStart, selectionEnd, anchors, didHandle: false };
  }

  const indent = match[1] ?? "";
  const marker = match[2] ?? "-";
  const numStr = match[3];
  const spacing = match[4] ?? " ";
  const content = match[5] ?? "";
  const prefixLen = indent.length + marker.length + spacing.length;

  // Pressing Enter while the cursor is inside the bullet marker itself: let browser handle.
  if (selectionStart < lineStart + prefixLen) {
    return { text, selectionStart, selectionEnd, anchors, didHandle: false };
  }

  // Empty bullet line: exit list by removing the marker and any anchor on that line.
  if (content.trim().length === 0 && selectionStart === selectionEnd) {
    const nextText = text.slice(0, lineStart) + text.slice(lineEnd);
    const nextAnchors = removeAnchor(anchors, currentLineIndex);
    return {
      text: nextText,
      selectionStart: lineStart,
      selectionEnd: lineStart,
      anchors: nextAnchors,
      didHandle: true,
    };
  }

  const nextMarker = numStr !== undefined ? `${Number.parseInt(numStr, 10) + 1}.` : marker;
  const insertion = `\n${indent}${nextMarker}${spacing}`;
  const nextText = text.slice(0, selectionStart) + insertion + text.slice(selectionEnd);
  const cursor = selectionStart + insertion.length;

  let nextAnchors = remapAnchors(text, nextText, anchors);
  if (isRecording) {
    nextAnchors = bindAnchor(nextAnchors, currentLineIndex + 1, elapsedMs);
  }

  return {
    text: nextText,
    selectionStart: cursor,
    selectionEnd: cursor,
    anchors: nextAnchors,
    didHandle: true,
  };
}

/**
 * If the user just typed a bullet prefix on an unanchored line while recording,
 * binds that line to `elapsedMs`.
 */
export function maybeBindNewBullet(
  prevText: string,
  nextText: string,
  cursorOffset: number,
  anchors: AnchorDraft[],
  elapsedMs: number,
): AnchorDraft[] {
  const lineIndex = lineIndexAtOffset(nextText, cursorOffset);
  if (anchors.some((a) => a.line_index === lineIndex)) {
    return anchors;
  }

  const lineStart = nextText.lastIndexOf("\n", Math.max(0, cursorOffset - 1)) + 1;
  const lineEndRaw = nextText.indexOf("\n", cursorOffset);
  const lineEnd = lineEndRaw === -1 ? nextText.length : lineEndRaw;
  const nextLine = nextText.slice(lineStart, lineEnd);

  if (!isBulletLine(nextLine)) {
    return anchors;
  }

  const prevLines = prevText.split("\n");
  const prevLine = prevLines[lineIndex] ?? "";
  if (isBulletLine(prevLine)) {
    return anchors;
  }

  return bindAnchor(anchors, lineIndex, elapsedMs);
}
