import { useMemo } from "react";
import { renderEnhancedMarkdown } from "../lib/citations";
import { useAppStore } from "../stores/appStore";
import { usePlayerStore } from "../stores/playerStore";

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
      <div className="flex flex-1 flex-col items-start justify-center px-16 py-10">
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
      className="min-h-0 flex-1 overflow-y-auto px-16 py-5"
      onClick={handleClick}
    >
      <article
        aria-label="Enhanced notes"
        className="max-w-2xl font-notes text-notes text-ink [&_a]:underline [&_a]:text-ink [&_blockquote]:my-3 [&_blockquote]:border-l-2 [&_blockquote]:border-line [&_blockquote]:pl-4 [&_blockquote]:text-muted [&_button.citation]:mx-0.5 [&_button.citation]:rounded-control [&_button.citation]:px-1 [&_button.citation]:font-ui [&_button.citation]:text-xs [&_button.citation]:tabular-nums [&_button.citation]:text-others [&_button.citation]:hover:underline [&_code]:rounded-control [&_code]:bg-rail [&_code]:px-1 [&_code]:font-mono [&_code]:text-[13px] [&_h1]:mt-5 [&_h1]:mb-2 [&_h1]:text-title [&_h1]:font-semibold [&_h2]:mt-5 [&_h2]:mb-2 [&_h2]:text-[19px] [&_h2]:leading-6 [&_h2]:font-semibold [&_h3]:mt-4 [&_h3]:mb-1.5 [&_h3]:text-notes [&_h3]:font-semibold [&_hr]:my-5 [&_hr]:border-line [&_li]:my-1 [&_ol]:my-2.5 [&_ol]:list-decimal [&_ol]:pl-6 [&_p]:my-2.5 [&_pre]:my-3 [&_pre]:overflow-x-auto [&_pre]:rounded-control [&_pre]:border [&_pre]:border-line [&_pre]:bg-rail [&_pre]:p-3 [&_pre_code]:bg-transparent [&_pre_code]:p-0 [&_strong]:font-semibold [&_table]:my-3 [&_table]:w-full [&_table]:border-collapse [&_td]:border [&_td]:border-line [&_td]:px-2 [&_td]:py-1 [&_th]:border [&_th]:border-line [&_th]:bg-rail [&_th]:px-2 [&_th]:py-1 [&_th]:text-left [&_ul]:my-2.5 [&_ul]:list-disc [&_ul]:pl-6"
        dangerouslySetInnerHTML={{ __html: html }}
      />
    </div>
  );
}
