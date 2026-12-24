import DOMPurify from "dompurify";
import { Marked, type Token, type Tokens } from "marked";
import type { LineOrigin, MemoryCitation } from "../types/ipc";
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

type BlockOrigin = "user" | "ai" | null;

interface TableProvenance {
  header: BlockOrigin;
  rows: BlockOrigin[];
}

interface ListItemProvenance {
  /** When true, the item wraps a nested list so `<li>` itself stays unmarked. */
  hasNestedList: boolean;
  origin: BlockOrigin;
}

function countNewlines(text: string): number {
  let count = 0;
  for (let i = 0; i < text.length; i++) {
    if (text[i] === "\n") count += 1;
  }
  return count;
}

function contentLineCount(raw: string): number {
  const trimmed = raw.replace(/\n+$/, "");
  return trimmed.length === 0 ? 0 : countNewlines(trimmed) + 1;
}

function originOfRange(origins: readonly LineOrigin[], start: number, end: number): BlockOrigin {
  let sawUser = false;
  let sawAi = false;
  for (let i = Math.max(0, start); i < Math.min(origins.length, end); i++) {
    const o = origins[i];
    if (o === "user") sawUser = true;
    else if (o === "ai") sawAi = true;
  }
  if (!sawUser && !sawAi) return null;
  // Multi-line blocks keep "from-user" only when every non-neutral line is from the user.
  return sawAi ? "ai" : "user";
}

function provenanceAttrs(origin: BlockOrigin): string {
  if (origin === "user") return ' class="from-user" title="From your notes"';
  if (origin === "ai") return ' class="from-ai"';
  return "";
}

function annotateTokens(
  tokens: readonly Token[],
  origins: readonly LineOrigin[],
  startLine: number,
  blockOrigins: WeakMap<object, BlockOrigin>,
  inlineOrigins: WeakMap<object, BlockOrigin>,
  listItemOrigins: WeakMap<object, ListItemProvenance>,
  tableOrigins: WeakMap<object, TableProvenance>,
): void {
  let cursor = startLine;
  for (const token of tokens) {
    const raw = typeof token.raw === "string" ? token.raw : "";
    const span = contentLineCount(raw);

    if (token.type === "paragraph") {
      blockOrigins.set(token, originOfRange(origins, cursor, cursor + span));
    } else if (token.type === "blockquote") {
      const quote = token as Tokens.Blockquote;
      blockOrigins.set(quote, originOfRange(origins, cursor, cursor + span));
      if (contentLineCount(quote.text) === span) {
        annotateTokens(
          quote.tokens,
          origins,
          cursor,
          blockOrigins,
          inlineOrigins,
          listItemOrigins,
          tableOrigins,
        );
      }
    } else if (token.type === "list") {
      const list = token as Tokens.List;
      let itemCursor = cursor;
      for (const item of list.items) {
        const itemSpan = contentLineCount(item.raw);
        const hasNestedList = item.tokens.some((t) => t.type === "list");
        if (hasNestedList) {
          const firstOrigin = originOfRange(origins, itemCursor, itemCursor + 1);
          listItemOrigins.set(item, { hasNestedList: true, origin: firstOrigin });
          let childCursor = itemCursor;
          let markedOwnText = false;
          for (const child of item.tokens) {
            if (!markedOwnText && child.type === "text") {
              inlineOrigins.set(child, firstOrigin);
              markedOwnText = true;
            } else if (!markedOwnText && child.type === "paragraph") {
              blockOrigins.set(child, firstOrigin);
              markedOwnText = true;
            } else {
              annotateTokens(
                [child],
                origins,
                childCursor,
                blockOrigins,
                inlineOrigins,
                listItemOrigins,
                tableOrigins,
              );
            }
            childCursor += countNewlines(typeof child.raw === "string" ? child.raw : "");
          }
        } else {
          listItemOrigins.set(item, {
            hasNestedList: false,
            origin: originOfRange(origins, itemCursor, itemCursor + itemSpan),
          });
          annotateTokens(
            item.tokens,
            origins,
            itemCursor,
            blockOrigins,
            inlineOrigins,
            listItemOrigins,
            tableOrigins,
          );
        }
        itemCursor += countNewlines(item.raw);
      }
    } else if (token.type === "table") {
      const table = token as Tokens.Table;
      const header = originOfRange(origins, cursor, cursor + 1);
      // Skip the delimiter row at cursor + 1.
      const rows = table.rows.map((_, idx) =>
        originOfRange(origins, cursor + 2 + idx, cursor + 3 + idx),
      );
      tableOrigins.set(table, { header, rows });
    }

    cursor += countNewlines(raw);
  }
}

function createEnhancedMarked(
  blockOrigins: WeakMap<object, BlockOrigin>,
  inlineOrigins: WeakMap<object, BlockOrigin>,
  listItemOrigins: WeakMap<object, ListItemProvenance>,
  tableOrigins: WeakMap<object, TableProvenance>,
): Marked {
  return new Marked({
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
      paragraph(token: Tokens.Paragraph) {
        const attrs = provenanceAttrs(blockOrigins.get(token) ?? null);
        return `<p${attrs}>${this.parser.parseInline(token.tokens)}</p>\n`;
      },
      blockquote(token: Tokens.Blockquote) {
        const attrs = provenanceAttrs(blockOrigins.get(token) ?? null);
        return `<blockquote${attrs}>\n${this.parser.parse(token.tokens)}</blockquote>\n`;
      },
      listitem(token: Tokens.ListItem) {
        const info = listItemOrigins.get(token);
        const body = this.parser.parse(token.tokens);
        if (!info || info.hasNestedList) {
          return `<li>${body}</li>\n`;
        }
        return `<li${provenanceAttrs(info.origin)}>${body}</li>\n`;
      },
      table(token: Tokens.Table) {
        const info = tableOrigins.get(token);
        let headerCells = "";
        for (const cell of token.header) {
          headerCells += this.tablecell(cell);
        }
        const headerRow = `<tr${provenanceAttrs(info?.header ?? null)}>\n${headerCells}</tr>\n`;
        let body = "";
        for (let r = 0; r < token.rows.length; r++) {
          const row = token.rows[r]!;
          let cells = "";
          for (const cell of row) {
            cells += this.tablecell(cell);
          }
          body += `<tr${provenanceAttrs(info?.rows[r] ?? null)}>\n${cells}</tr>\n`;
        }
        const bodySection = body ? `<tbody>${body}</tbody>` : "";
        return `<table>\n<thead>\n${headerRow}</thead>\n${bodySection}</table>\n`;
      },
      text(token: Tokens.Text | Tokens.Escape) {
        const inner =
          "tokens" in token && token.tokens
            ? this.parser.parseInline(token.tokens)
            : replaceCitationsInEscapedText(token.text);
        const origin = inlineOrigins.get(token);
        if (origin) {
          return `<span${provenanceAttrs(origin)}>${inner}</span>`;
        }
        return inner;
      },
    },
  });
}

/**
 * Renders enhanced markdown notes to sanitised HTML with clickable `[MM:SS]` buttons
 * outside code blocks and inline code spans. When `origins` has one entry per line
 * of `markdown`, user-authored and transcript-added blocks carry provenance classes.
 */
export function renderEnhancedMarkdown(markdown: string, origins?: LineOrigin[]): string {
  const lines = markdown.split("\n");
  const hasProvenance =
    Array.isArray(origins) && origins.length > 0 && origins.length === lines.length;

  let rendered: string;
  if (hasProvenance) {
    const blockOrigins = new WeakMap<object, BlockOrigin>();
    const inlineOrigins = new WeakMap<object, BlockOrigin>();
    const listItemOrigins = new WeakMap<object, ListItemProvenance>();
    const tableOrigins = new WeakMap<object, TableProvenance>();
    const instance = createEnhancedMarked(
      blockOrigins,
      inlineOrigins,
      listItemOrigins,
      tableOrigins,
    );
    const tokens = instance.lexer(markdown);
    annotateTokens(tokens, origins, 0, blockOrigins, inlineOrigins, listItemOrigins, tableOrigins);
    rendered = instance.parser(tokens);
  } else {
    rendered = enhancedMarked.parse(markdown, { async: false });
  }

  return DOMPurify.sanitize(rendered, {
    ALLOWED_TAGS,
    ALLOWED_ATTR,
    ALLOW_DATA_ATTR: false,
    ALLOW_ARIA_ATTR: false,
  });
}

const FROM_USER_TAG_RE = /<[a-z][^>]*\bclass="[^"]*\bfrom-user\b[^"]*"/i;
const FROM_AI_TAG_RE = /<[a-z][^>]*\bclass="[^"]*\bfrom-ai\b[^"]*"/i;

/** True when rendered enhanced-notes HTML contains both user and AI provenance blocks. */
export function hasBothProvenanceKinds(html: string): boolean {
  return FROM_USER_TAG_RE.test(html) && FROM_AI_TAG_RE.test(html);
}

/** Removes provenance attributes (`class`, `style`, `title`) and `<button>` elements before copying. */
export function stripProvenanceFromFragment(root: DocumentFragment | HTMLElement): void {
  for (const btn of [...root.querySelectorAll("button")]) {
    btn.remove();
  }
  const elements =
    root instanceof HTMLElement
      ? [root, ...root.querySelectorAll("*")]
      : [...root.querySelectorAll("*")];
  for (const el of elements) {
    el.removeAttribute("class");
    el.removeAttribute("style");
    el.removeAttribute("title");
  }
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
