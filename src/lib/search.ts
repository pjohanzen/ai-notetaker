import { MATCH_END, MATCH_START } from "../types/ipc";

export interface SnippetPart {
  text: string;
  matched: boolean;
}

/**
 * Splits a plain-text search snippet containing `MATCH_START`/`MATCH_END` markers
 * into renderable text runs. Never interprets HTML.
 */
export function splitSearchSnippet(snippet: string): SnippetPart[] {
  const parts: SnippetPart[] = [];
  let i = 0;
  let matched = false;
  let buffer = "";

  while (i < snippet.length) {
    const ch = snippet[i];
    if (ch === MATCH_START) {
      if (buffer.length > 0) {
        parts.push({ text: buffer, matched });
        buffer = "";
      }
      matched = true;
    } else if (ch === MATCH_END) {
      if (buffer.length > 0) {
        parts.push({ text: buffer, matched });
        buffer = "";
      }
      matched = false;
    } else if (ch !== undefined) {
      buffer += ch;
    }
    i++;
  }

  if (buffer.length > 0) {
    parts.push({ text: buffer, matched });
  }

  return parts;
}
