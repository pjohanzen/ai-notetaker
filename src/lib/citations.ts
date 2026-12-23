import DOMPurify from "dompurify";
import { Marked, type Tokens } from "marked";
import type { MemoryCitation } from "../types/ipc";
import { formatTimestamp } from "./time";

export interface CitationMatch {
  start: number;
  end: number;
  label: string;
  ms: number;
}

export const ENHANCED_MARKDOWN_CLASS =
  "max-w-2xl font-notes text-notes text-ink [&_a]:underline [&_a]:text-ink [&_blockquote]:my-3 [&_blockquote]:border-l-2 [&_blockquote]:border-line [&_blockquote]:pl-4 [&_blockquote]:text-muted [&_button.citation]:mx-0.5 [&_button.citation]:rounded-control [&_button.citation]:px-1 [&_button.citation]:font-ui [&_button.citation]:text-xs [&_button.citation]:tabular-nums [&_button.citation]:text-others [&_button.citation]:hover:underline [&_code]:rounded-control [&_code]:bg-rail [&_code]:px-1 [&_code]:font-mono [&_code]:text-[13px] [&_h1]:mt-5 [&_h1]:mb-2 [&_h1]:text-title [&_h1]:font-semibold [&_h2]:mt-5 [&_h2]:mb-2 [&_h2]:text-[19px] [&_h2]:leading-6 [&_h2]:font-semibold [&_h3]:mt-4 [&_h3]:mb-1.5 [&_h3]:text-notes [&_h3]:font-semibold [&_hr]:my-5 [&_hr]:border-line [&_li]:my-1 [&_ol]:my-2.5 [&_ol]:list-decimal [&_ol]:pl-6 [&_p]:my-2.5 [&_pre]:my-3 [&_pre]:overflow-x-auto [&_pre]:rounded-control [&_pre]:border [&_pre]:border-line [&_pre]:bg-rail [&_pre]:p-3 [&_pre_code]:bg-transparent [&_pre_code]:p-0 [&_strong]:font-semibold [&_table]:my-3 [&_table]:w-full [&_table]:border-collapse [&_td]:border [&_td]:border-line [&_td]:px-2 [&_td]:py-1 [&_th]:border [&_th]:border-line [&_th]:bg-rail [&_th]:px-2 [&_th]:py-1 [&_th]:text-left [&_ul]:my-2.5 [&_ul]:list-disc [&_ul]:pl-6";

export const MEMORY_MARKDOWN_CLASS =
  "font-notes text-sm text-ink [&_a]:underline [&_a]:text-ink [&_blockquote]:my-2 [&_blockquote]:border-l-2 [&_blockquote]:border-line [&_blockquote]:pl-3 [&_blockquote]:text-muted [&_.memory-citation]:rounded-control [&_.memory-citation]:font-ui [&_.memory-citation]:text-xs [&_.memory-citation]:tabular-nums [&_.memory-citation]:text-others [&_.memory-citation]:hover:underline [&_code]:rounded-control [&_code]:bg-paper [&_code]:px-1 [&_code]:font-mono [&_code]:text-xs [&_li]:my-0.5 [&_ol]:my-1.5 [&_ol]:list-decimal [&_ol]:pl-5 [&_p]:my-1.5 [&_pre]:my-2 [&_pre]:overflow-x-auto [&_pre]:rounded-control [&_pre]:border [&_pre]:border-line [&_pre]:bg-paper [&_pre]:p-2 [&_strong]:font-semibold [&_ul]:my-1.5 [&_ul]:list-disc [&_ul]:pl-5";

export const PLAIN_TEXT_CITATIONS_CLASS =
  "max-w-2xl whitespace-pre-wrap font-notes text-sm text-ink [&_button.citation]:mx-0.5 [&_button.citation]:rounded-control [&_button.citation]:px-1 [&_button.citation]:font-ui [&_button.citation]:text-xs [&_button.citation]:tabular-nums [&_button.citation]:text-others [&_button.citation]:hover:underline";

const CITATION_RE = /\[(\d{2,}):(\d{2})\]/g;

function escapeHtml(text: string): string {
  return text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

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

function replaceCitationsInEscapedText(rawText: string): string {
  const citations = findCitations(rawText);
  if (citations.length === 0) {
    return escapeHtml(rawText);
  }
  let out = "";
  let cursor = 0;
  for (const c of citations) {
    if (c.start > cursor) {
      out += escapeHtml(rawText.slice(cursor, c.start));
    }
    const readable = `${c.label.slice(1, -1)}`;
    out += `<button type="button" class="citation" data-ms="${c.ms}" aria-label="Play from ${readable}">${escapeHtml(c.label)}</button>`;
    cursor = c.end;
  }
  if (cursor < rawText.length) {
    out += escapeHtml(rawText.slice(cursor));
  }
  return out;
}

function isSafeLinkHref(href: string): boolean {
  try {
    const parsed = new URL(href, "https://example.invalid");
    return parsed.protocol === "http:" || parsed.protocol === "https:" || parsed.protocol === "mailto:";
  } catch {
    return false;
  }
}

const enhancedMarked = new Marked({
  gfm: true,
  breaks: false,
  renderer: {
    // Raw HTML from LLM output is dropped so untrusted markup never reaches the DOM.
    html() {
      return "";
    },
    code({ text, lang }: Tokens.Code) {
      const langClass = lang ? ` class="language-${escapeHtml(lang.split(/\s+/)[0] ?? "")}"` : "";
      return `<pre><code${langClass}>${escapeHtml(text)}</code></pre>\n`;
    },
    codespan({ text }: Tokens.Codespan) {
      return `<code>${escapeHtml(text)}</code>`;
    },
    link({ href, title, tokens }: Tokens.Link) {
      const inner = this.parser.parseInline(tokens);
      if (!href || !isSafeLinkHref(href)) {
        return inner;
      }
      const titleAttr = title ? ` title="${escapeHtml(title)}"` : "";
      return `<a href="${escapeHtml(href)}"${titleAttr} rel="noopener noreferrer">${inner}</a>`;
    },
    text(token: Tokens.Text | Tokens.Escape) {
      if ("tokens" in token && token.tokens) {
        return this.parser.parseInline(token.tokens);
      }
      return replaceCitationsInEscapedText(token.text);
    },
  },
});

const ALLOWED_TAGS = [
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "p",
  "br",
  "hr",
  "ul",
  "ol",
  "li",
  "blockquote",
  "pre",
  "code",
  "strong",
  "em",
  "del",
  "a",
  "table",
  "thead",
  "tbody",
  "tr",
  "th",
  "td",
  "button",
  "span",
];

const ALLOWED_ATTR = [
  "href",
  "title",
  "rel",
  "type",
  "class",
  "data-ms",
  "data-citation-index",
  "aria-label",
  "role",
  "tabindex",
];

/**
 * Renders enhanced markdown notes to sanitised HTML with clickable `[MM:SS]` buttons
 * outside code blocks and inline code spans.
 */
export function renderEnhancedMarkdown(markdown: string): string {
  const rendered = enhancedMarked.parse(markdown, { async: false });
  return DOMPurify.sanitize(rendered, {
    ALLOWED_TAGS,
    ALLOWED_ATTR,
    ALLOW_DATA_ATTR: false,
    ALLOW_ARIA_ATTR: false,
  });
}

/**
 * Escapes untrusted plain text and converts valid `[MM:SS]` tokens into clickable
 * citation buttons. No other HTML tags are allowed through.
 */
export function renderPlainTextWithCitations(text: string): string {
  const rendered = replaceCitationsInEscapedText(text);
  return DOMPurify.sanitize(rendered, {
    ALLOWED_TAGS: ["button"],
    ALLOWED_ATTR: ["type", "class", "data-ms", "aria-label"],
    ALLOW_DATA_ATTR: false,
    ALLOW_ARIA_ATTR: false,
  });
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

const MEMORY_MARKER_RE = /\[\[(\d+)\]\]/g;

function replaceMemoryMarkers(rawText: string, citations: MemoryCitation[]): string {
  MEMORY_MARKER_RE.lastIndex = 0;
  let out = "";
  let cursor = 0;
  let match: RegExpExecArray | null;
  while ((match = MEMORY_MARKER_RE.exec(rawText)) !== null) {
    if (match.index > cursor) {
      out += escapeHtml(rawText.slice(cursor, match.index));
    }
    const indexStr = match[1];
    const index = indexStr !== undefined ? Number.parseInt(indexStr, 10) : -1;
    const citation = Number.isSafeInteger(index) && index >= 0 ? citations[index] : undefined;
    if (citation) {
      const { display, aria } = formatMemoryCitationLabel(citation);
      // Not a <button>: WebKit lays one out as a box, which breaks the sentence around it.
      out += `<span role="link" tabindex="0" class="memory-citation" data-citation-index="${index}" aria-label="${escapeHtml(aria)}">${escapeHtml(display)}</span>`;
    }
    cursor = match.index + match[0].length;
  }
  if (cursor < rawText.length) {
    out += escapeHtml(rawText.slice(cursor));
  }
  return out;
}

/**
 * Renders a memory answer to sanitised HTML. `[[n]]` becomes a link pointing to
 * `citations[n]`; unknown markers disappear; plain `[MM:SS]` stays plain text.
 */
export function renderMemoryMarkdown(markdown: string, citations: MemoryCitation[]): string {
  const memoryMarked = new Marked({
    gfm: true,
    breaks: false,
    renderer: {
      html() {
        return "";
      },
      code({ text, lang }: Tokens.Code) {
        const langClass = lang ? ` class="language-${escapeHtml(lang.split(/\s+/)[0] ?? "")}"` : "";
        return `<pre><code${langClass}>${escapeHtml(text)}</code></pre>\n`;
      },
      codespan({ text }: Tokens.Codespan) {
        return `<code>${escapeHtml(text)}</code>`;
      },
      link({ href, title, tokens }: Tokens.Link) {
        const inner = this.parser.parseInline(tokens);
        if (!href || !isSafeLinkHref(href)) {
          return inner;
        }
        const titleAttr = title ? ` title="${escapeHtml(title)}"` : "";
        return `<a href="${escapeHtml(href)}"${titleAttr} rel="noopener noreferrer">${inner}</a>`;
      },
      text(token: Tokens.Text | Tokens.Escape) {
        if ("tokens" in token && token.tokens) {
          return this.parser.parseInline(token.tokens);
        }
        return replaceMemoryMarkers(token.text, citations);
      },
    },
  });

  const rendered = memoryMarked.parse(markdown, { async: false });
  return DOMPurify.sanitize(rendered, {
    ALLOWED_TAGS,
    ALLOWED_ATTR,
    ALLOW_DATA_ATTR: false,
    ALLOW_ARIA_ATTR: false,
  });
}
