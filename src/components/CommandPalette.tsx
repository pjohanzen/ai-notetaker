import { useCallback, useEffect, useRef, useState } from "react";
import { useFocusTrap } from "../hooks/useFocusTrap";
import { copyToClipboard } from "../lib/clipboard";
import { formatAppError } from "../lib/errors";
import { splitSearchSnippet } from "../lib/search";
import { spaceLabel } from "../lib/spaces";
import { formatMeetingDate, formatTimestamp } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { useSpacesStore } from "../stores/spacesStore";
import { api, type SearchHit } from "../types/ipc";

/** How long typing waits before asking the backend for matching meetings. */
export const PALETTE_SEARCH_DEBOUNCE_MS = 120;
const MAX_RECENT_MEETINGS = 8;
const MAX_SEARCH_HITS = 15;

interface PaletteItem {
  id: string;
  label: string;
  hint?: string;
  /** Extra words a query can match besides the label and hint. */
  keywords?: string;
  run: () => void | Promise<void>;
}

interface PaletteGroup {
  key: string;
  label: string;
  items: PaletteItem[];
  note?: string;
  noteTone?: "muted" | "alert";
}

function plainSnippet(snippet: string): string {
  return splitSearchSnippet(snippet)
    .map((part) => part.text)
    .join("")
    .replace(/\s+/g, " ")
    .trim();
}

function timestampLabel(hit: SearchHit): string {
  const time = hit.start_ms !== null ? formatTimestamp(hit.start_ms) : "";
  const snippet = plainSnippet(hit.snippet);
  if (time && snippet) return `${time} · ${snippet}`;
  return time || snippet;
}

export function CommandPalette() {
  const activeMeeting = useAppStore((s) => s.activeMeeting);
  const meetings = useAppStore((s) => s.meetings);
  const startRecording = useAppStore((s) => s.startRecording);
  const startVoiceMemo = useAppStore((s) => s.startVoiceMemo);
  const selectMeeting = useAppStore((s) => s.selectMeeting);
  const setActiveRail = useAppStore((s) => s.setActiveRail);
  const setActiveView = useAppStore((s) => s.setActiveView);
  const setActiveTab = useAppStore((s) => s.setActiveTab);
  const setMoveMeetingId = useAppStore((s) => s.setMoveMeetingId);
  const openSettings = useAppStore((s) => s.openSettings);
  const setCommandPaletteOpen = useAppStore((s) => s.setCommandPaletteOpen);

  const spaces = useSpacesStore((s) => s.spaces);
  const setSpaceFilter = useSpacesStore((s) => s.setFilter);

  const panelRef = useRef<HTMLDivElement>(null);
  const searchSeqRef = useRef(0);

  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const [searchHits, setSearchHits] = useState<SearchHit[]>([]);
  const [searching, setSearching] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);

  const handleClose = useCallback(() => {
    setCommandPaletteOpen(false);
  }, [setCommandPaletteOpen]);

  useFocusTrap(panelRef, true, handleClose);

  const trimmed = query.trim();

  // Meetings search is debounced and ignores responses that arrive after a newer query.
  useEffect(() => {
    const term = query.trim();
    const seq = ++searchSeqRef.current;
    if (!term) {
      setSearchHits([]);
      setSearching(false);
      setSearchError(null);
      return;
    }
    setSearchHits([]);
    setSearching(true);
    setSearchError(null);
    const timer = window.setTimeout(() => {
      api
        .searchMeetings(term, MAX_SEARCH_HITS)
        .then((result) => {
          if (seq !== searchSeqRef.current) return;
          setSearchHits(Array.isArray(result) ? result : []);
          setSearching(false);
        })
        .catch((error) => {
          if (seq !== searchSeqRef.current) return;
          setSearchHits([]);
          setSearching(false);
          setSearchError(formatAppError(error, "Search failed").message);
        });
    }, PALETTE_SEARCH_DEBOUNCE_MS);

    return () => {
      window.clearTimeout(timer);
    };
  }, [query]);

  const copyNotice = async () => {
    const notice = useAppStore.getState().settings?.disclosure_notice ?? "";
    if (await copyToClipboard(notice)) {
      useAppStore.getState().announce("Copied");
    } else {
      useAppStore.setState({ noticeError: "Could not copy the notice to the clipboard." });
    }
  };

  const exportDiagnostics = async () => {
    try {
      const name = await api.exportRedactedDiagnostics();
      if (name !== null) {
        useAppStore.getState().announce(`Saved ${name}`);
      }
    } catch (error) {
      useAppStore.setState({
        noticeError: formatAppError(error, "Could not export diagnostics").message,
      });
    }
  };

  const q = trimmed.toLowerCase();
  const matchesQuery = (...parts: Array<string | null | undefined>): boolean => {
    if (!q) return true;
    return parts.some((part) => typeof part === "string" && part.toLowerCase().includes(q));
  };

  // ------------------------------------------------------------ Quick actions
  const quickActions: PaletteItem[] = [
    {
      id: "start-meeting",
      label: "Start Meeting",
      hint: "Record a new meeting",
      keywords: "record new start meeting",
      run: () => void startRecording(null),
    },
    {
      id: "quick-voice-memo",
      label: "Quick Voice Memo",
      hint: "Microphone-only memo",
      keywords: "voice memo quick microphone note",
      run: () => void startVoiceMemo(null),
    },
    {
      id: "ask-memory",
      label: "Ask Memory",
      hint: "Ask across past meetings",
      keywords: "ask memory question search",
      run: () => {
        setActiveRail("memory");
        if (useAppStore.getState().activeView !== "meeting") {
          void setActiveView("meeting");
        }
      },
    },
    {
      id: "open-commitments-hub",
      label: "Open Commitments Hub",
      hint: "Every meeting's commitments",
      keywords: "commitments hub tasks open loops",
      run: () => void setActiveView("commitments_hub"),
    },
    {
      id: "copy-disclosure-notice",
      label: "Copy Disclosure Notice",
      hint: "Copy the notice for the call's chat",
      keywords: "copy notice clipboard disclosure",
      run: () => void copyNotice(),
    },
    {
      id: "open-settings",
      label: "Open Settings",
      hint: "Preferences, keys and health",
      keywords: "settings preferences options",
      run: () => openSettings("general"),
    },
    {
      id: "export-diagnostics",
      label: "Export Redacted Diagnostics",
      hint: "Save a support report",
      keywords: "export diagnostics support redacted health",
      run: () => void exportDiagnostics(),
    },
  ];
  const filteredQuickActions = quickActions.filter((item) =>
    matchesQuery(item.label, item.hint, item.keywords),
  );

  // ------------------------------------------------------------------ Spaces
  const spaceItems: PaletteItem[] = [
    {
      id: "space-all",
      label: "All meetings",
      hint: "Show every Space in the sidebar",
      keywords: "spaces filter all meetings",
      run: () => setSpaceFilter(null),
    },
    {
      id: "space-vault-root",
      label: "Vault root",
      hint: "Show meetings in the vault folder",
      keywords: "spaces filter vault root general",
      run: () => setSpaceFilter(""),
    },
    ...spaces.map((space) => ({
      id: `space-${space.path}`,
      label: space.path,
      hint: `${space.meetings} ${space.meetings === 1 ? "meeting" : "meetings"}`,
      keywords: `${space.path} ${space.name} space`,
      run: () => setSpaceFilter(space.path),
    })),
  ];
  if (activeMeeting) {
    spaceItems.push({
      id: "move-current-meeting",
      label: "Move current meeting…",
      hint: `Move ${activeMeeting.title} to another Space`,
      keywords: "move current meeting space",
      run: () => setMoveMeetingId(activeMeeting.id),
    });
  }
  const filteredSpaces = spaceItems.filter((item) =>
    matchesQuery(item.label, item.hint, item.keywords),
  );

  // ---------------------------------------------------------------- Meetings
  const meetingItems: PaletteItem[] = trimmed
    ? searchHits.map((hit, index) => ({
        id: `hit-${hit.meeting_id}-${hit.source}-${hit.start_ms ?? "none"}-${index}`,
        label: hit.meeting_title,
        hint: timestampLabel(hit),
        keywords: `${hit.meeting_title} meeting`,
        run: () => void selectMeeting(hit.meeting_id, hit.start_ms),
      }))
    : meetings
        .slice()
        .sort((a, b) => b.created_at.localeCompare(a.created_at))
        .slice(0, MAX_RECENT_MEETINGS)
        .map((meeting) => ({
          id: `meeting-${meeting.id}`,
          label: meeting.title,
          hint: `${formatMeetingDate(meeting.created_at)} · ${spaceLabel(meeting.space)}`,
          keywords: `${meeting.title} ${meeting.space} recent`,
          run: () => void selectMeeting(meeting.id, null),
        }));

  // ----------------------------------------------------------------- Recipes
  const recipeItems: PaletteItem[] =
    activeMeeting && matchesQuery("Recipes", "recipe run template", activeMeeting.title)
      ? [
          {
            id: "recipes-tab",
            label: "Recipes",
            hint: `Jump to Recipes for ${activeMeeting.title}`,
            keywords: "recipes run template",
            run: () => {
              setActiveTab("recipes");
              void setActiveView("meeting");
            },
          },
        ]
      : [];

  const groups: PaletteGroup[] = [];
  if (filteredQuickActions.length > 0) {
    groups.push({ key: "quick", label: "Quick Actions", items: filteredQuickActions });
  }
  if (filteredSpaces.length > 0) {
    groups.push({ key: "spaces", label: "Spaces", items: filteredSpaces });
  }
  if (trimmed) {
    if (searchError) {
      groups.push({
        key: "meetings",
        label: "Meetings",
        items: [],
        note: searchError,
        noteTone: "alert",
      });
    } else if (searching && meetingItems.length === 0) {
      groups.push({
        key: "meetings",
        label: "Meetings",
        items: [],
        note: "Searching…",
        noteTone: "muted",
      });
    } else if (meetingItems.length > 0) {
      groups.push({
        key: "meetings",
        label: "Meetings",
        items: meetingItems,
        ...(searching ? { note: "Searching…", noteTone: "muted" as const } : {}),
      });
    } else {
      groups.push({
        key: "meetings",
        label: "Meetings",
        items: [],
        note: "No meetings match.",
        noteTone: "muted",
      });
    }
  } else if (meetingItems.length > 0) {
    groups.push({ key: "meetings", label: "Meetings", items: meetingItems });
  }
  if (recipeItems.length > 0) {
    groups.push({ key: "recipes", label: "Recipes", items: recipeItems });
  }

  const flattened = groups.flatMap((group) => group.items);
  const indexById = new Map(flattened.map((item, index) => [item.id, index]));
  const activePosition =
    flattened.length === 0 ? -1 : Math.min(activeIndex, flattened.length - 1);
  const activeItem = activePosition >= 0 ? flattened[activePosition] : undefined;

  const execute = (item: PaletteItem) => {
    handleClose();
    try {
      const result = item.run();
      if (result) void Promise.resolve(result).catch(() => {});
    } catch {
      // Each action reports its own failure.
    }
  };

  const handleKeyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      handleClose();
      return;
    }
    if (flattened.length === 0) return;

    switch (event.key) {
      case "ArrowDown":
        event.preventDefault();
        setActiveIndex((Math.min(activeIndex, flattened.length - 1) + 1) % flattened.length);
        break;
      case "ArrowUp":
        event.preventDefault();
        setActiveIndex(
          (Math.min(activeIndex, flattened.length - 1) - 1 + flattened.length) %
            flattened.length,
        );
        break;
      case "Home":
        event.preventDefault();
        setActiveIndex(0);
        break;
      case "End":
        event.preventDefault();
        setActiveIndex(flattened.length - 1);
        break;
      case "Enter": {
        event.preventDefault();
        if (activeItem) execute(activeItem);
        break;
      }
      default:
        break;
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-ink/30 px-4 pt-16"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) handleClose();
      }}
    >
      <div
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        aria-label="Command palette"
        tabIndex={-1}
        className="flex max-h-[min(70vh,560px)] w-full max-w-lg flex-col overflow-hidden rounded-panel border border-line bg-raised text-ink"
      >
        <div className="shrink-0 border-b border-line px-3 py-2.5">
          <input
            type="text"
            role="combobox"
            aria-expanded="true"
            aria-controls="command-palette-list"
            aria-activedescendant={activeItem ? `palette-option-${activeItem.id}` : undefined}
            aria-autocomplete="list"
            aria-label="Search commands and meetings"
            placeholder="Search commands, meetings, spaces…"
            value={query}
            onChange={(event) => {
              setQuery(event.target.value);
              setActiveIndex(0);
            }}
            onKeyDown={handleKeyDown}
            autoComplete="off"
            spellCheck={false}
            className="w-full rounded-control border border-line bg-paper px-3 py-1.5 text-sm text-ink placeholder:text-muted"
          />
        </div>

        <div
          id="command-palette-list"
          role="listbox"
          aria-label="Command palette results"
          className="min-h-0 flex-1 overflow-y-auto p-1.5"
        >
          {groups.length === 0 ? (
            <p role="status" className="px-2.5 py-3 text-xs text-muted">
              No matching commands.
            </p>
          ) : (
            groups.map((group) => (
              <div
                key={group.key}
                role="group"
                aria-labelledby={`palette-group-${group.key}`}
                className="py-1"
              >
                <div
                  id={`palette-group-${group.key}`}
                  className="px-2.5 pt-1.5 pb-1 text-xs font-medium text-muted"
                >
                  {group.label}
                </div>
                {group.items.map((item) => {
                  const index = indexById.get(item.id) ?? 0;
                  const selected = index === activePosition;
                  return (
                    <button
                      key={item.id}
                      id={`palette-option-${item.id}`}
                      type="button"
                      role="option"
                      aria-label={item.label}
                      aria-selected={selected}
                      tabIndex={-1}
                      onMouseEnter={() => setActiveIndex(index)}
                      onClick={() => execute(item)}
                      className={`flex w-full items-baseline justify-between gap-3 rounded-control px-2.5 py-1.5 text-left ${
                        selected ? "bg-rail text-ink" : "text-ink hover:bg-rail/60"
                      }`}
                    >
                      <span className="min-w-0 truncate text-sm">{item.label}</span>
                      {item.hint ? (
                        <span className="max-w-[55%] shrink-0 truncate text-xs text-muted">
                          {item.hint}
                        </span>
                      ) : null}
                    </button>
                  );
                })}
                {group.note ? (
                  <p
                    role={group.noteTone === "alert" ? "alert" : "status"}
                    className={`px-2.5 py-1.5 text-xs ${
                      group.noteTone === "alert" ? "text-record" : "text-muted"
                    }`}
                  >
                    {group.note}
                  </p>
                ) : null}
              </div>
            ))
          )}
        </div>

        <div className="flex shrink-0 items-center justify-between border-t border-line px-3 py-1.5 text-xs text-muted">
          <span>↑↓ navigate · ↵ select · esc close</span>
          <span className="tabular-nums">
            {flattened.length} {flattened.length === 1 ? "result" : "results"}
          </span>
        </div>
      </div>
    </div>
  );
}
