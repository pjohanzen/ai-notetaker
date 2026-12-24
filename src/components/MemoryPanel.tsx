import { useEffect, useMemo, useRef, useState } from "react";
import { MEMORY_MARKDOWN_CLASS, renderMemoryMarkdown } from "../lib/citations";
import { commitmentDetails } from "../lib/commitments";
import { spaceLabel } from "../lib/spaces";
import { useAppStore } from "../stores/appStore";
import { useMemoryStore, type MemoryMessage } from "../stores/memoryStore";
import { useSpacesStore } from "../stores/spacesStore";
import type { MemoryCitation } from "../types/ipc";
import { SpaceSelect } from "./SpaceSelect";

function MemoryAnswerBody({
  message,
  onCitationClick,
}: {
  message: MemoryMessage;
  onCitationClick: (citation: MemoryCitation) => void;
}) {
  const answer = message.answer;
  const html = useMemo(
    () =>
      answer && answer.grounded
        ? renderMemoryMarkdown(answer.text, answer.citations)
        : "",
    [answer],
  );

  if (message.pending) {
    return <p className="text-xs text-muted">Looking through your meetings…</p>;
  }

  if (message.error) {
    return (
      <p className="text-xs text-record" role="alert">
        {message.error}
      </p>
    );
  }

  if (!answer) return null;

  if (!answer.grounded) {
    // Never style ungrounded output as an answer from meetings or show sources.
    return <p className="text-sm text-muted">{answer.text}</p>;
  }

  const open = (event: React.SyntheticEvent<HTMLDivElement>) => {
    const target = event.target;
    if (!(target instanceof Element)) return;

    if (target.closest("a")) {
      event.preventDefault();
      return;
    }

    const index = target.closest(".memory-citation")?.getAttribute("data-citation-index");
    const citation = index ? answer.citations[Number.parseInt(index, 10)] : undefined;
    if (citation) onCitationClick(citation);
  };

  return (
    <div
      onClick={open}
      onKeyDown={(event) => {
        if (event.key === "Enter") open(event);
      }}
      className={MEMORY_MARKDOWN_CLASS}
      dangerouslySetInnerHTML={{ __html: html }}
    />
  );
}

export function MemoryPanel() {
  const activeRail = useAppStore((s) => s.activeRail);
  const selectMeeting = useAppStore((s) => s.selectMeeting);
  const openMemoryCitation = useAppStore((s) => s.openMemoryCitation);
  const openSettings = useAppStore((s) => s.openSettings);

  const messages = useMemoryStore((s) => s.messages);
  const isAsking = useMemoryStore((s) => s.isAsking);
  const status = useMemoryStore((s) => s.status);
  const openCommitments = useMemoryStore((s) => s.openCommitments);
  const commitmentError = useMemoryStore((s) => s.commitmentError);
  const ask = useMemoryStore((s) => s.ask);
  const loadStatus = useMemoryStore((s) => s.loadStatus);
  const loadOpenCommitments = useMemoryStore((s) => s.loadOpenCommitments);
  const toggleCommitmentStatus = useMemoryStore((s) => s.toggleCommitmentStatus);
  const askSpace = useMemoryStore((s) => s.askSpace);
  const setAskSpace = useMemoryStore((s) => s.setAskSpace);
  const spaces = useSpacesStore((s) => s.spaces);

  const [draft, setDraft] = useState("");
  const scrollRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (activeRail !== "memory") return;
    void loadStatus();
    void loadOpenCommitments();
  }, [activeRail, loadStatus, loadOpenCommitments]);

  useEffect(() => {
    const el = scrollRef.current;
    if (el && messages.length > 0) {
      el.scrollTop = el.scrollHeight;
    }
  }, [messages]);

  if (activeRail !== "memory") {
    return null;
  }

  const handleSubmit = () => {
    const trimmed = draft.trim();
    if (!trimmed || isAsking) return;
    setDraft("");
    void ask(trimmed);
  };

  const handleCitationClick = (citation: MemoryCitation) => {
    void openMemoryCitation(citation, { allowAudio: true });
  };

  const keywordOnly =
    status?.mode === "keyword_only" ||
    messages[messages.length - 1]?.answer?.mode === "keyword_only";

  return (
    <aside
      aria-label="Memory"
      className="flex h-full w-64 shrink-0 flex-col border-l border-line bg-rail lg:w-80"
    >
      <div className="flex h-9 shrink-0 items-center justify-between border-b border-line px-3">
        <h2 className="text-xs font-medium text-muted">Memory</h2>
      </div>

      {keywordOnly ? (
        <div
          role="status"
          className="space-y-1 border-b border-line bg-paper px-3 py-2 text-xs text-muted"
        >
          <p className="font-medium text-ink">Keyword search only</p>
          {status?.reason ? <p>{status.reason}</p> : null}
          <button
            type="button"
            onClick={() => openSettings("ai")}
            className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
          >
            Open Settings
          </button>
        </div>
      ) : null}

      <div ref={scrollRef} className="min-h-0 flex-1 overflow-y-auto px-3 py-3">
        {messages.length === 0 ? (
          <div className="space-y-3">
            <h3 className="text-xs font-medium text-muted">Open commitments</h3>
            {commitmentError ? (
              <p className="text-xs text-record" role="alert">
                {commitmentError}
              </p>
            ) : null}
            {openCommitments.length === 0 ? (
              <p className="text-xs text-muted">
                Ask a question about past meetings below. Open commitments will appear here.
              </p>
            ) : (
              <ul className="space-y-2">
                {openCommitments.map((item) => (
                  <li
                    key={item.id}
                    className="flex items-start gap-2 rounded-control border border-line bg-paper px-2.5 py-2"
                  >
                    <input
                      id={`mem-commitment-${item.id}`}
                      type="checkbox"
                      checked={item.status === "done"}
                      onChange={() => void toggleCommitmentStatus(item)}
                      className="mt-0.5 shrink-0"
                    />
                    <div className="min-w-0 flex-1 space-y-0.5">
                      <label
                        htmlFor={`mem-commitment-${item.id}`}
                        className={`block font-notes text-xs ${
                          item.status === "done" ? "text-muted line-through" : "text-ink"
                        }`}
                      >
                        {item.text}
                      </label>
                      <button
                        type="button"
                        onClick={() => void selectMeeting(item.meeting_id, item.timestamp_ms)}
                        className="block max-w-full truncate text-left text-xs text-muted hover:text-ink"
                      >
                        {commitmentDetails(item)}
                      </button>
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </div>
        ) : (
          <ul className="space-y-4">
            {messages.map((message) => (
              <li key={message.id} className="space-y-1.5">
                <p className="rounded-control border border-line bg-paper px-2.5 py-1.5 text-xs font-medium text-ink">
                  {message.question}
                </p>
                {message.space !== null ? (
                  <p className="px-0.5 text-xs text-muted">In {spaceLabel(message.space)}</p>
                ) : null}
                <div className="px-0.5">
                  <MemoryAnswerBody
                    message={message}
                    onCitationClick={(citation) => void handleCitationClick(citation)}
                  />
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>

      <form
        onSubmit={(e) => {
          e.preventDefault();
          handleSubmit();
        }}
        className="shrink-0 space-y-2 border-t border-line p-2.5"
      >
        <div className="flex items-center gap-2">
          <label htmlFor="memory-space" className="shrink-0 text-xs text-muted">
            Ask in
          </label>
          <SpaceSelect id="memory-space" value={askSpace} spaces={spaces} onChange={setAskSpace} />
        </div>
        <label htmlFor="memory-question" className="sr-only">
          Ask across your meetings
        </label>
        <textarea
          id="memory-question"
          rows={2}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              handleSubmit();
            }
          }}
          placeholder="Ask across your meetings…"
          className="w-full resize-none rounded-control border border-line bg-paper px-2.5 py-1.5 text-sm text-ink placeholder:text-muted"
        />
        <div className="flex justify-end">
          <button
            type="submit"
            disabled={isAsking || !draft.trim()}
            className="rounded-control bg-ink px-3.5 py-1.5 text-sm font-medium text-paper hover:opacity-90 disabled:opacity-50"
          >
            {isAsking ? "Looking through your meetings…" : "Ask"}
          </button>
        </div>
      </form>
    </aside>
  );
}
