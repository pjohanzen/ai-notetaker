import { useMemo } from "react";
import {
  ENHANCED_MARKDOWN_CLASS,
  hasBothProvenanceKinds,
  renderEnhancedMarkdown,
  stripProvenanceFromFragment,
} from "../lib/citations";
import { useAppStore } from "../stores/appStore";
import { usePlayerStore } from "../stores/playerStore";
import { CopyMenu } from "./CopyMenu";

const BLOCK_TAGS = new Set([
  "P",
  "DIV",
  "LI",
  "UL",
  "OL",
  "H1",
  "H2",
  "H3",
  "H4",
  "H5",
  "H6",
  "BLOCKQUOTE",
  "PRE",
  "TABLE",
  "THEAD",
  "TBODY",
  "TR",
  "SECTION",
  "ARTICLE",
  "HEADER",
  "FOOTER",
  "HR",
]);

interface PlainTextSegment {
  text: string;
  preserveWhitespace: boolean;
}

interface PlainTextLine {
  text: string;
  preserveWhitespace: boolean;
}

function extractPreText(node: Node): string {
  let out = "";
  for (const child of node.childNodes) {
    if (child.nodeType === Node.TEXT_NODE) {
      out += child.textContent ?? "";
    } else if (child.nodeType === Node.ELEMENT_NODE) {
      const el = child as Element;
      if (el.tagName === "BR") {
        out += "\n";
      } else {
        out += extractPreText(el);
      }
    }
  }
  return out;
}

function collectPlainTextSegments(node: Node, out: PlainTextSegment[]): void {
  for (const child of node.childNodes) {
    if (child.nodeType === Node.TEXT_NODE) {
      out.push({ text: child.textContent ?? "", preserveWhitespace: false });
    } else if (child.nodeType === Node.ELEMENT_NODE) {
      const el = child as Element;
      if (el.tagName === "BR") {
        out.push({ text: "\n", preserveWhitespace: false });
        continue;
      }
      if (el.tagName === "PRE") {
        // Preformatted blocks keep their exact spacing, tabs, and line breaks.
        out.push({ text: "\n", preserveWhitespace: false });
        out.push({ text: extractPreText(el), preserveWhitespace: true });
        out.push({ text: "\n", preserveWhitespace: false });
        continue;
      }
      const isBlock = BLOCK_TAGS.has(el.tagName);
      if (isBlock) out.push({ text: "\n", preserveWhitespace: false });
      collectPlainTextSegments(el, out);
      if (isBlock) out.push({ text: "\n", preserveWhitespace: false });
    }
  }
}

function segmentsToLines(segments: readonly PlainTextSegment[]): PlainTextLine[] {
  const lines: PlainTextLine[] = [];
  let current = "";
  let currentPreserve = false;
  for (const segment of segments) {
    for (const ch of segment.text) {
      if (ch === "\n") {
        lines.push({
          text: current,
          preserveWhitespace: currentPreserve || segment.preserveWhitespace,
        });
        current = "";
        currentPreserve = false;
      } else {
        current += ch;
        if (segment.preserveWhitespace) currentPreserve = true;
      }
    }
  }
  lines.push({ text: current, preserveWhitespace: currentPreserve });
  return lines;
}

function fragmentToPlainText(root: Node): string {
  const segments: PlainTextSegment[] = [];
  collectPlainTextSegments(root, segments);

  const normalized = segmentsToLines(segments).map((line) =>
    line.preserveWhitespace
      ? line
      : { ...line, text: line.text.replace(/[ \t]+/g, " ").trim() },
  );

  const collapsed: PlainTextLine[] = [];
  let blankNonPreRun = 0;
  for (const line of normalized) {
    const isBlankNonPre = !line.preserveWhitespace && line.text === "";
    if (isBlankNonPre) {
      blankNonPreRun += 1;
      if (blankNonPreRun > 1) continue;
    } else {
      blankNonPreRun = 0;
    }
    collapsed.push(line);
  }

  while (collapsed.length > 0 && !collapsed[0]!.preserveWhitespace && collapsed[0]!.text === "") {
    collapsed.shift();
  }
  while (collapsed.length > 0) {
    const last = collapsed[collapsed.length - 1]!;
    if (last.preserveWhitespace || last.text !== "") break;
    collapsed.pop();
  }

  return collapsed.map((line) => line.text).join("\n");
}

export function EnhancedNotes() {
  const activeMeetingId = useAppStore((s) => s.activeMeetingId);
  const enhancedNotes = useAppStore((s) => s.enhancedNotes);
  const enhancedOrigins = useAppStore((s) => s.enhancedOrigins);
  const isEnhancing = useAppStore((s) => s.isEnhancing);
  const enhanceNotes = useAppStore((s) => s.enhanceNotes);
  const playFrom = usePlayerStore((s) => s.playFrom);

  const html = useMemo(
    () => (enhancedNotes ? renderEnhancedMarkdown(enhancedNotes, enhancedOrigins) : ""),
    [enhancedNotes, enhancedOrigins],
  );
  const showLegend = useMemo(() => hasBothProvenanceKinds(html), [html]);

  if (!activeMeetingId) {
    return null;
  }

  if (!enhancedNotes) {
    return (
      <div className="flex flex-1 flex-col items-start justify-center px-6 py-10 lg:px-16">
        <h2 className="font-notes text-[18px] leading-6 text-ink">No enhanced notes yet</h2>
        <p className="mt-1.5 max-w-md text-sm text-muted">
          Enhancing turns your raw notes and transcript into a structured summary with timestamp
          citations. Your raw notes stay untouched.
        </p>
        <button
          type="button"
          disabled={isEnhancing}
          onClick={() => void enhanceNotes(activeMeetingId)}
          className="mt-4 rounded-control bg-ink px-3.5 py-1.5 text-sm font-medium text-paper hover:opacity-90 disabled:opacity-50"
        >
          {isEnhancing ? "Enhancing…" : "Enhance notes"}
        </button>
      </div>
    );
  }

  const handleClick = (event: React.MouseEvent<HTMLDivElement>) => {
    const target = event.target;
    if (!(target instanceof Element)) return;

    const anchor = target.closest("a");
    if (anchor) {
      // Never navigate the app window from markdown links.
      event.preventDefault();
      return;
    }

    const citation = target.closest("button.citation");
    if (citation instanceof HTMLButtonElement) {
      const msRaw = citation.getAttribute("data-ms");
      if (msRaw !== null) {
        const ms = Number.parseInt(msRaw, 10);
        if (Number.isFinite(ms) && ms >= 0) {
          playFrom(activeMeetingId, ms, null);
        }
      }
    }
  };

  const handleCopy = (event: React.ClipboardEvent<HTMLElement>) => {
    const selection = window.getSelection();
    if (!selection || selection.isCollapsed || selection.rangeCount === 0) return;
    const range = selection.getRangeAt(0);
    if (!event.currentTarget.contains(range.commonAncestorContainer)) return;

    const wrapper = document.createElement("div");
    wrapper.appendChild(range.cloneContents());
    stripProvenanceFromFragment(wrapper);

    // Strip provenance attributes and citation buttons so nothing internal leaves the app.
    const plain = fragmentToPlainText(wrapper);
    event.clipboardData.setData("text/html", wrapper.innerHTML);
    event.clipboardData.setData("text/plain", plain || selection.toString());
    event.preventDefault();
  };

  return (
    <div
      className="min-h-0 flex-1 overflow-y-auto px-6 py-5 lg:px-16"
      onClick={handleClick}
    >
      <div className="mb-3 max-w-2xl">
        <CopyMenu meetingId={activeMeetingId} source={{ kind: "enhanced" }} />
      </div>
      {showLegend ? (
        <p className="mb-2 max-w-2xl text-xs text-muted">
          Stronger text keeps your own words. Dimmer text was added from the transcript.
        </p>
      ) : null}
      <article
        aria-label="Enhanced notes"
        className={ENHANCED_MARKDOWN_CLASS}
        onCopy={handleCopy}
        dangerouslySetInnerHTML={{ __html: html }}
      />
    </div>
  );
}
