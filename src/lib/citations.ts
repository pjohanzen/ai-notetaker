import DOMPurify from "dompurify";
import { Marked, type Tokens } from "marked";
import type { MemoryCitation } from "../types/ipc";
import {
  findCitations,
  formatMemoryCitationLabel,
} from "./citationLabels";

export {
  CITATION_RE,
  ENHANCED_MARKDOWN_CLASS,
  MEMORY_MARKDOWN_CLASS,
  PLAIN_TEXT_CITATIONS_CLASS,
  findCitations,
  formatMemoryCitationLabel,
  parseCitation,
  shortTitle,
  type CitationMatch,
} from "./citationLabels";

function escapeHtml(text: string): string {
  return text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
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
