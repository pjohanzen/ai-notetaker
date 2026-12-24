import type { MemoryCitation } from "../types/ipc";
import { formatTimestamp } from "./time";

export interface CitationMatch {
  start: number;
  end: number;
  label: string;
  ms: number;
}

export const ENHANCED_MARKDOWN_CLASS =
  "max-w-2xl font-notes text-notes text-ink [&_a]:underline [&_a]:text-ink [&_blockquote]:my-3 [&_blockquote]:border-l-2 [&_blockquote]:border-line [&_blockquote]:pl-4 [&_blockquote]:text-muted [&_button.citation]:mx-0.5 [&_button.citation]:rounded-control [&_button.citation]:px-1 [&_button.citation]:font-ui [&_button.citation]:text-xs [&_button.citation]:tabular-nums [&_button.citation]:text-others [&_button.citation]:hover:underline [&_code]:rounded-control [&_code]:bg-rail [&_code]:px-1 [&_code]:font-mono [&_code]:text-[13px] [&_h1]:mt-5 [&_h1]:mb-2 [&_h1]:text-title [&_h1]:font-semibold [&_h2]:mt-5 [&_h2]:mb-2 [&_h2]:text-[19px] [&_h2]:leading-6 [&_h2]:font-semibold [&_h3]:mt-4 [&_h3]:mb-1.5 [&_h3]:text-notes [&_h3]:font-semibold [&_hr]:my-5 [&_hr]:border-line [&_li]:my-1 [&_ol]:my-2.5 [&_ol]:list-decimal [&_ol]:pl-6 [&_p]:my-2.5 [&_pre]:my-3 [&_pre]:overflow-x-auto [&_pre]:rounded-control [&_pre]:border [&_pre]:border-line [&_pre]:bg-rail [&_pre]:p-3 [&_pre_code]:bg-transparent [&_pre_code]:p-0 [&_strong]:font-semibold [&_table]:my-3 [&_table]:w-full [&_table]:border-collapse [&_td]:border [&_td]:border-line [&_td]:px-2 [&_td]:py-1 [&_th]:border [&_th]:border-line [&_th]:bg-rail [&_th]:px-2 [&_th]:py-1 [&_th]:text-left [&_ul]:my-2.5 [&_ul]:list-disc [&_ul]:pl-6 [&_.from-user]:text-ink [&_.from-ai]:text-muted";

export const MEMORY_MARKDOWN_CLASS =
  "font-notes text-sm text-ink [&_a]:underline [&_a]:text-ink [&_blockquote]:my-2 [&_blockquote]:border-l-2 [&_blockquote]:border-line [&_blockquote]:pl-3 [&_blockquote]:text-muted [&_.memory-citation]:rounded-control [&_.memory-citation]:font-ui [&_.memory-citation]:text-xs [&_.memory-citation]:tabular-nums [&_.memory-citation]:text-others [&_.memory-citation]:hover:underline [&_code]:rounded-control [&_code]:bg-paper [&_code]:px-1 [&_code]:font-mono [&_code]:text-xs [&_li]:my-0.5 [&_ol]:my-1.5 [&_ol]:list-decimal [&_ol]:pl-5 [&_p]:my-1.5 [&_pre]:my-2 [&_pre]:overflow-x-auto [&_pre]:rounded-control [&_pre]:border [&_pre]:border-line [&_pre]:bg-paper [&_pre]:p-2 [&_strong]:font-semibold [&_ul]:my-1.5 [&_ul]:list-disc [&_ul]:pl-5";

export const PLAIN_TEXT_CITATIONS_CLASS =
  "max-w-2xl whitespace-pre-wrap font-notes text-sm text-ink [&_button.citation]:mx-0.5 [&_button.citation]:rounded-control [&_button.citation]:px-1 [&_button.citation]:font-ui [&_button.citation]:text-xs [&_button.citation]:tabular-nums [&_button.citation]:text-others [&_button.citation]:hover:underline";

export const CITATION_RE = /\[(\d{2,}):(\d{2})\]/g;

/**
 * Parses minutes and seconds from a citation token. Minutes are uncapped (`75:30` is valid);
 * seconds must be `00` through `59` (`99:99` and `01:60` are rejected).
 */
export function parseCitation(minutesStr: string, secondsStr: string): number | null {
  if (!/^\d{2,}$/.test(minutesStr) || !/^\d{2}$/.test(secondsStr)) {
    return null;
  }
  const minutes = Number.parseInt(minutesStr, 10);
  const seconds = Number.parseInt(secondsStr, 10);
  if (!Number.isSafeInteger(minutes) || seconds < 0 || seconds >= 60) {
    return null;
  }
  return (minutes * 60 + seconds) * 1000;
}

export function findCitations(text: string): CitationMatch[] {
  const matches: CitationMatch[] = [];
  CITATION_RE.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = CITATION_RE.exec(text)) !== null) {
    const minutesStr = match[1];
    const secondsStr = match[2];
    if (minutesStr === undefined || secondsStr === undefined) continue;
    const ms = parseCitation(minutesStr, secondsStr);
    if (ms === null) continue;
    matches.push({
      start: match.index,
      end: match.index + match[0].length,
      label: match[0],
      ms,
    });
  }
  return matches;
}

const MAX_CITED_TITLE = 36;

/** Keeps a citation shorter than what it supports. Its label still says the whole title. */
export function shortTitle(title: string): string {
  const letters = [...title];
  if (letters.length <= MAX_CITED_TITLE) return title;
  return `${letters.slice(0, MAX_CITED_TITLE - 1).join("").trimEnd()}…`;
}

/** Builds the visible `[Meeting title @ MM:SS]` text and full accessible label for a citation. */
export function formatMemoryCitationLabel(citation: MemoryCitation): {
  display: string;
  aria: string;
} {
  const timeSuffix =
    citation.start_ms !== null ? ` @ ${formatTimestamp(citation.start_ms)}` : "";
  return {
    display: `[${shortTitle(citation.meeting_title)}${timeSuffix}]`,
    aria: `Open ${citation.meeting_title}${timeSuffix}`,
  };
}
