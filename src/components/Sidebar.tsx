import { open } from "@tauri-apps/plugin-dialog";
import { useEffect, useRef, useState } from "react";
import { AUDIO_EXTENSIONS } from "../lib/audio";
import { formatAppError } from "../lib/errors";
import { splitSearchSnippet } from "../lib/search";
import { inSpace } from "../lib/spaces";
import { formatDuration, formatMeetingDate, formatTimestamp } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { useRecordingStore } from "../stores/recordingStore";
import { useSpacesStore } from "../stores/spacesStore";
import { api, type ImportProgress, type SearchHit } from "../types/ipc";
import { SpaceSelect } from "./SpaceSelect";
import { UpcomingSection } from "./UpcomingSection";

const ROW_ACTION =
  "rounded-control px-1.5 py-0.5 text-xs text-muted hover:text-ink disabled:opacity-40";

function SnippetText({ snippet }: { snippet: string }) {
  const parts = splitSearchSnippet(snippet);
  return (
    <span>
      {parts.map((part, index) =>
        part.matched ? (
          <mark
            key={index}
            className="rounded-sm bg-ink/12 px-0.5 text-ink"
          >
            {part.text}
          </mark>
        ) : (
          <span key={index}>{part.text}</span>
        ),
      )}
    </span>
  );
}

function importLabel(progress: ImportProgress): string {
  switch (progress.stage) {
    case "converting":
      return progress.message || "Converting audio…";
    case "transcribing":
      return progress.message || "Transcribing…";
    case "failed":
      return progress.message || "Import failed";
    case "done":
      return "";
  }
}

export function Sidebar() {
  const meetings = useAppStore((s) => s.meetings);
  const activeMeetingId = useAppStore((s) => s.activeMeetingId);
  const importProgress = useAppStore((s) => s.importProgress);
  const selectMeeting = useAppStore((s) => s.selectMeeting);
  const setSettingsOpen = useAppStore((s) => s.setSettingsOpen);
  const importAudio = useAppStore((s) => s.importAudio);
  const setConfirmDialog = useAppStore((s) => s.setConfirmDialog);
  const deleteMeeting = useAppStore((s) => s.deleteMeeting);
  const setMoveMeetingId = useAppStore((s) => s.setMoveMeetingId);
  const setSpacesDialogOpen = useAppStore((s) => s.setSpacesDialogOpen);
  const setCommandPaletteOpen = useAppStore((s) => s.setCommandPaletteOpen);
  const setActiveView = useAppStore((s) => s.setActiveView);
  const startVoiceMemo = useAppStore((s) => s.startVoiceMemo);
  const activeView = useAppStore((s) => s.activeView);
  const isRecordingActionPending = useAppStore((s) => s.isRecordingActionPending);
  const hasVault = useAppStore((s) => Boolean(s.settings?.vault_path));
  const recordingMeetingId = useRecordingStore((s) => s.meetingId);
  const isRecording = recordingMeetingId !== null;
  const spaces = useSpacesStore((s) => s.spaces);
  const filter = useSpacesStore((s) => s.filter);
  const setFilter = useSpacesStore((s) => s.setFilter);

  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<SearchHit[]>([]);
  const [searching, setSearching] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);
  const searchSeqRef = useRef(0);

  useEffect(() => {
    const trimmed = query.trim();
    const seq = ++searchSeqRef.current;

    if (!trimmed) {
      setHits([]);
      setSearching(false);
      setSearchError(null);
      return;
    }

    setSearching(true);
    setSearchError(null);

    const timer = window.setTimeout(() => {
      api
        .searchMeetings(trimmed)
        .then((result) => {
          if (seq !== searchSeqRef.current) return;
          setHits(result);
          setSearching(false);
        })
        .catch((error) => {
          if (seq !== searchSeqRef.current) return;
          setHits([]);
          setSearching(false);
          setSearchError(formatAppError(error, "Search failed").message);
        });
    }, 150);

    return () => {
      window.clearTimeout(timer);
    };
  }, [query]);

  const handleImportClick = async () => {
    setImporting(true);
    try {
      const selected = await open({
        title: "Import audio recording",
        multiple: true,
        directory: false,
        filters: [{ name: "Audio", extensions: [...AUDIO_EXTENSIONS] }],
      });
      const paths = Array.isArray(selected)
        ? selected
        : typeof selected === "string"
          ? [selected]
          : [];
      for (const path of paths) {
        await importAudio(path);
      }
    } catch (error) {
      setSearchError(formatAppError(error, "Could not open file picker").message);
    } finally {
      setImporting(false);
    }
  };

  const showingSearch = query.trim().length > 0;
  const shownMeetings = meetings.filter((m) => inSpace(m.space, filter));
  const spaceOf = (meetingId: string) => meetings.find((m) => m.id === meetingId)?.space ?? "";

  return (
    <aside
      aria-label="Meetings"
      className="flex h-full w-52 shrink-0 flex-col border-r border-line bg-rail lg:w-60"
    >
      <div className="border-b border-line p-2.5">
        <div className="flex items-center gap-1.5">
          <input
            type="search"
            aria-label="Search meetings"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search"
            className="min-w-0 flex-1 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
          />
          <button
            type="button"
            aria-label="Open command palette"
            title="Command palette (⌘K)"
            onClick={() => setCommandPaletteOpen(true)}
            className="shrink-0 rounded-control border border-line bg-paper px-1.5 py-1 text-xs text-muted hover:bg-raised hover:text-ink"
          >
            ⌘K
          </button>
        </div>
        {!hasVault ? null : spaces.length > 0 ? (
          <div className="mt-2 flex flex-col items-stretch gap-1.5 lg:flex-row lg:items-center">
            <label htmlFor="space-filter" className="sr-only">
              Space
            </label>
            <SpaceSelect
              id="space-filter"
              value={filter}
              spaces={spaces}
              onChange={setFilter}
              withCounts
            />
            <button
              type="button"
              onClick={() => setSpacesDialogOpen(true)}
              className="shrink-0 self-start rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-raised lg:self-auto"
            >
              Spaces…
            </button>
          </div>
        ) : (
          <button
            type="button"
            onClick={() => setSpacesDialogOpen(true)}
            className="mt-2 rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-raised"
          >
            New Space
          </button>
        )}
      </div>

      <div className="flex-1 overflow-y-auto px-1.5 py-2">
        {!showingSearch ? <UpcomingSection /> : null}
        {showingSearch ? (
          <div className="space-y-0.5" aria-live="polite">
            {searching ? (
              <p className="px-2 py-2 text-xs text-muted">Searching…</p>
            ) : searchError ? (
              <p className="px-2 py-2 text-xs text-record" role="alert">
                {searchError}
              </p>
            ) : hits.length === 0 ? (
              <p className="px-2 py-2 text-xs text-muted">No matches found.</p>
            ) : (
              hits.map((hit, idx) => (
                <button
                  key={`${hit.meeting_id}-${hit.source}-${hit.start_ms ?? "none"}-${idx}`}
                  type="button"
                  onClick={() => void selectMeeting(hit.meeting_id, hit.start_ms)}
                  className="block w-full rounded-control px-2 py-1.5 text-left hover:bg-raised"
                >
                  <div className="flex items-baseline justify-between gap-2">
                    <span className="truncate text-sm font-medium text-ink">
                      {hit.meeting_title}
                    </span>
                    {hit.start_ms !== null ? (
                      <span className="shrink-0 text-xs tabular-nums text-muted">
                        {formatTimestamp(hit.start_ms)}
                      </span>
                    ) : null}
                  </div>
                  <div className="mt-0.5 line-clamp-2 text-xs text-muted">
                    {spaceOf(hit.meeting_id) ? <span>{spaceOf(hit.meeting_id)} · </span> : null}
                    <SnippetText snippet={hit.snippet} />
                  </div>
                </button>
              ))
            )}
          </div>
        ) : meetings.length === 0 && filter === null ? (
          <p className="px-2 py-3 text-xs text-muted">
            No meetings yet. Start recording or drop an audio file anywhere on this window.
          </p>
        ) : shownMeetings.length === 0 ? (
          <p className="px-2 py-3 text-xs text-muted">
            No meetings in this Space yet. New recordings go here while it is selected.
          </p>
        ) : (
          <ul className="space-y-0.5">
            {shownMeetings.map((meeting) => {
              const selected = meeting.id === activeMeetingId;
              const isLive = meeting.id === recordingMeetingId;
              const progress = importProgress[meeting.id];
              const progressText = progress ? importLabel(progress) : "";

              return (
                <li key={meeting.id} className="group relative">
                  <button
                    type="button"
                    onClick={() => void selectMeeting(meeting.id)}
                    aria-current={selected ? "true" : undefined}
                    className={`block w-full rounded-control px-2 py-1.5 pr-7 text-left ${
                      selected ? "bg-raised text-ink" : "text-ink hover:bg-raised/60"
                    }`}
                  >
                    <div className="flex items-center gap-1.5">
                      {isLive ? (
                        <span
                          className="h-2 w-2 shrink-0 rounded-full bg-record"
                          aria-label="Recording"
                        />
                      ) : null}
                      <span className="min-w-0 truncate text-sm font-medium">{meeting.title}</span>
                      {meeting.kind === "voice_memo" ? (
                        <span className="shrink-0 rounded-control border border-line bg-paper px-1 text-xs text-muted">
                          Memo
                        </span>
                      ) : null}
                    </div>
                    <div className="mt-0.5 flex items-center justify-between gap-2 text-xs text-muted">
                      <span className="truncate">{formatMeetingDate(meeting.created_at)}</span>
                      <span className="shrink-0 tabular-nums">
                        {isLive ? "Live" : formatDuration(meeting.duration_sec)}
                      </span>
                    </div>
                    {progressText ? (
                      <div
                        className={`mt-0.5 truncate text-xs ${
                          progress?.stage === "failed" ? "text-record" : "text-muted"
                        }`}
                      >
                        {progressText}
                      </div>
                    ) : null}
                  </button>

                  {/* Siblings of the row's button: a button never sits inside another. */}
                  <div className="absolute top-1 right-1 flex items-center rounded-control bg-raised opacity-0 group-hover:opacity-100 focus-within:opacity-100">
                    <button
                      type="button"
                      aria-label={`Move ${meeting.title}`}
                      disabled={isLive}
                      title={isLive ? "Stop the recording to move this meeting." : "Move to another Space"}
                      onClick={() => setMoveMeetingId(meeting.id)}
                      className={ROW_ACTION}
                    >
                      Move
                    </button>
                    <button
                      type="button"
                      aria-label={`Delete ${meeting.title}`}
                      title="Delete meeting"
                      onClick={() =>
                        setConfirmDialog({
                          title: `Delete "${meeting.title}"?`,
                          body: "This removes the Markdown notes file, transcript, anchors, and any saved audio recording for this meeting. This cannot be undone.",
                          confirmLabel: "Delete meeting",
                          onConfirm: () => deleteMeeting(meeting.id),
                        })
                      }
                      className={`${ROW_ACTION} hover:text-record`}
                    >
                      ×
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </div>

      <div className="flex flex-col gap-1 border-t border-line p-2">
        <button
          type="button"
          aria-current={activeView === "commitments_hub" ? "page" : undefined}
          onClick={() => void setActiveView("commitments_hub")}
          className={`w-full rounded-control px-2.5 py-1 text-left text-xs ${
            activeView === "commitments_hub"
              ? "bg-raised font-medium text-ink"
              : "text-muted hover:bg-raised hover:text-ink"
          }`}
        >
          Commitments
        </button>
        <button
          type="button"
          disabled={isRecording || isRecordingActionPending}
          title={
            isRecording
              ? "Stop the recording to start a voice memo."
              : "Start a quick microphone-only voice memo"
          }
          onClick={() => void startVoiceMemo(null)}
          className="w-full rounded-control px-2.5 py-1 text-left text-xs text-muted hover:bg-raised hover:text-ink disabled:opacity-40"
        >
          Quick voice memo
        </button>
        <button
          type="button"
          disabled={importing}
          onClick={() => void handleImportClick()}
          className="w-full rounded-control px-2.5 py-1.5 text-left text-sm text-ink hover:bg-raised disabled:opacity-50"
        >
          {importing ? "Opening…" : "Import audio"}
        </button>
        <button
          type="button"
          onClick={() => setSettingsOpen(true)}
          className="w-full rounded-control px-2.5 py-1.5 text-left text-sm text-ink hover:bg-raised"
        >
          Settings
        </button>
      </div>
    </aside>
  );
}
