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

const MAX_CITED_TITLE = 36;

/** Keeps a citation shorter than what it supports. Its label still says the whole title. */
function shortTitle(title: string): string {
  const letters = [...title];
  if (letters.length <= MAX_CITED_TITLE) return title;
  return `${letters.slice(0, MAX_CITED_TITLE - 1).join("").trimEnd()}…`;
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
      const timeSuffix =
        citation.start_ms !== null ? ` @ ${formatTimestamp(citation.start_ms)}` : "";
      const display = `[${shortTitle(citation.meeting_title)}${timeSuffix}]`;
      const aria = `Open ${citation.meeting_title}${timeSuffix}`;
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
