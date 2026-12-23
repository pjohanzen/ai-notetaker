import { useMemo } from "react";
import { ENHANCED_MARKDOWN_CLASS, renderEnhancedMarkdown } from "../lib/citations";
import { useAppStore } from "../stores/appStore";
import { usePlayerStore } from "../stores/playerStore";
import { CopyMenu } from "./CopyMenu";

export function EnhancedNotes() {
  const activeMeetingId = useAppStore((s) => s.activeMeetingId);
  const enhancedNotes = useAppStore((s) => s.enhancedNotes);
  const isEnhancing = useAppStore((s) => s.isEnhancing);
  const enhanceNotes = useAppStore((s) => s.enhanceNotes);
  const playFrom = usePlayerStore((s) => s.playFrom);

  const html = useMemo(
    () => (enhancedNotes ? renderEnhancedMarkdown(enhancedNotes) : ""),
    [enhancedNotes],
  );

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

  return (
    <div
      className="min-h-0 flex-1 overflow-y-auto px-6 py-5 lg:px-16"
      onClick={handleClick}
    >
      <div className="mb-3 max-w-2xl">
        <CopyMenu meetingId={activeMeetingId} source={{ kind: "enhanced" }} />
      </div>
      <article
        aria-label="Enhanced notes"
        className={ENHANCED_MARKDOWN_CLASS}
        dangerouslySetInnerHTML={{ __html: html }}
      />
    </div>
  );
}
