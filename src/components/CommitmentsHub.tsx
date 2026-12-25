import { useEffect, useRef, useState } from "react";
import { formatAppError } from "../lib/errors";
import { formatTimestamp } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { useSpacesStore } from "../stores/spacesStore";
import {
  api,
  type CommitmentDraft,
  type CommitmentHubFilter,
  type CommitmentHubItem,
  type CommitmentHubPage,
  type CommitmentStatus,
} from "../types/ipc";

/** How long typing waits before filtering commitments by text. */
export const HUB_QUERY_DEBOUNCE_MS = 120;
const PAGE_SIZE = 50;

function normalizePage(value: CommitmentHubPage | null | undefined): CommitmentHubPage {
  return {
    items: Array.isArray(value?.items) ? value.items : [],
    total: value?.total ?? 0,
    open_count: value?.open_count ?? 0,
    done_count: value?.done_count ?? 0,
    owners: Array.isArray(value?.owners) ? value.owners : [],
  };
}

function editDraft(item: CommitmentHubItem, owner: string, dueHint: string): CommitmentDraft {
  return {
    text: item.text,
    owner: owner.trim() || null,
    due_hint: dueHint.trim() || null,
    timestamp_ms: item.timestamp_ms,
  };
}

function sourceLabel(item: CommitmentHubItem): string {
  const time = item.timestamp_ms !== null ? formatTimestamp(item.timestamp_ms) : null;
  const timePart = time ? ` [${time}]` : "";
  const audioPart = item.meeting_has_audio ? " · audio" : "";
  return `${item.meeting_title}${timePart}${audioPart}`;
}

export function CommitmentsHub() {
  const spaces = useSpacesStore((s) => s.spaces);
  const openCommitmentSource = useAppStore((s) => s.openCommitmentSource);

  const [statusFilter, setStatusFilter] = useState<CommitmentStatus | undefined>("open");
  const [spaceFilter, setSpaceFilter] = useState<string | null>(null);
  const [ownerFilter, setOwnerFilter] = useState("");
  const [query, setQuery] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");

  const [page, setPage] = useState<CommitmentHubPage | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [editingId, setEditingId] = useState<string | null>(null);
  const [editOwner, setEditOwner] = useState("");
  const [editDue, setEditDue] = useState("");
  const [savingEdit, setSavingEdit] = useState(false);

  const loadSeqRef = useRef(0);

  // Debounce the text query; an emptied box applies at once.
  useEffect(() => {
    const trimmed = query.trim();
    if (trimmed === debouncedQuery) return;
    if (!trimmed) {
      setDebouncedQuery("");
      return;
    }
    const timer = window.setTimeout(() => setDebouncedQuery(trimmed), HUB_QUERY_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [query, debouncedQuery]);

  const buildFilter = (offset: number): CommitmentHubFilter => {
    const filter: CommitmentHubFilter = { limit: PAGE_SIZE, offset };
    if (statusFilter) filter.status = statusFilter;
    if (spaceFilter !== null) filter.space = spaceFilter;
    if (ownerFilter) filter.owner = ownerFilter;
    if (debouncedQuery) filter.query = debouncedQuery;
    return filter;
  };

  useEffect(() => {
    const seq = ++loadSeqRef.current;
    setLoading(true);
    setLoadingMore(false);
    setError(null);
    const filter = buildFilter(0);
    api
      .listCommitmentsHub(filter)
      .then((next) => {
        if (seq !== loadSeqRef.current) return;
        setPage(normalizePage(next));
        setLoading(false);
      })
      .catch((err) => {
        if (seq !== loadSeqRef.current) return;
        setError(formatAppError(err, "Could not load commitments").message);
        setLoading(false);
      });
    return () => {
      loadSeqRef.current += 1;
    };
    // buildFilter is derived from these four values only.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [statusFilter, spaceFilter, ownerFilter, debouncedQuery]);

  const loadMore = async () => {
    if (!page || loadingMore || page.items.length >= page.total) return;
    const seq = loadSeqRef.current;
    const offset = page.items.length;
    setLoadingMore(true);
    setError(null);
    try {
      const next = normalizePage(await api.listCommitmentsHub(buildFilter(offset)));
      if (seq !== loadSeqRef.current) return;
      setPage((previous) => {
        if (!previous) return next;
        const seen = new Set(previous.items.map((item) => item.id));
        return {
          ...next,
          items: [...previous.items, ...next.items.filter((item) => !seen.has(item.id))],
        };
      });
    } catch (err) {
      if (seq !== loadSeqRef.current) return;
      setError(formatAppError(err, "Could not load commitments").message);
    } finally {
      if (seq === loadSeqRef.current) setLoadingMore(false);
    }
  };

  const applyStatus = (
    previous: CommitmentHubPage,
    id: string,
    from: CommitmentStatus,
    to: CommitmentStatus,
  ): CommitmentHubPage => {
    if (from === to) return previous;
    const wasOpen = from === "open";
    const nowOpen = to === "open";
    return {
      ...previous,
      items: previous.items.map((entry) => (entry.id === id ? { ...entry, status: to } : entry)),
      open_count: Math.max(0, previous.open_count + (nowOpen ? 1 : 0) - (wasOpen ? 1 : 0)),
      done_count: Math.max(0, previous.done_count + (nowOpen ? 0 : 1) - (wasOpen ? 0 : 1)),
    };
  };

  const toggleStatus = async (item: CommitmentHubItem) => {
    const next: CommitmentStatus = item.status === "open" ? "done" : "open";
    setError(null);
    // Shown at once, then confirmed or rolled back by the backend.
    setPage((previous) => (previous ? applyStatus(previous, item.id, item.status, next) : previous));
    try {
      const saved = await api.setCommitmentStatus(item.id, next);
      const savedStatus: CommitmentStatus = saved?.status ?? next;
      if (savedStatus !== next) {
        setPage((previous) =>
          previous ? applyStatus(previous, item.id, next, savedStatus) : previous,
        );
      }
    } catch (err) {
      setPage((previous) =>
        previous ? applyStatus(previous, item.id, next, item.status) : previous,
      );
      setError(formatAppError(err, "Could not update commitment").message);
    }
  };

  const beginEdit = (item: CommitmentHubItem) => {
    setEditingId(item.id);
    setEditOwner(item.owner ?? "");
    setEditDue(item.due_hint ?? "");
  };

  const commitEdit = async (item: CommitmentHubItem, event: React.FormEvent) => {
    event.preventDefault();
    if (savingEdit) return;
    const draft = editDraft(item, editOwner, editDue);
    setSavingEdit(true);
    setError(null);
    try {
      const updated = await api.updateCommitment(item.id, draft);
      setPage((previous) => {
        if (!previous) return previous;
        const owners = [...previous.owners];
        if (updated?.owner && !owners.includes(updated.owner)) owners.push(updated.owner);
        return {
          ...previous,
          owners,
          items: previous.items.map((entry) =>
            entry.id === item.id
              ? {
                  ...entry,
                  owner: updated?.owner ?? draft.owner,
                  due_hint: updated?.due_hint ?? draft.due_hint,
                }
              : entry,
          ),
        };
      });
      setEditingId(null);
    } catch (err) {
      setError(formatAppError(err, "Could not update commitment").message);
    } finally {
      setSavingEdit(false);
    }
  };

  const removeCommitment = async (item: CommitmentHubItem) => {
    setError(null);
    try {
      await api.deleteCommitment(item.id);
      const wasOpen = item.status === "open";
      setPage((previous) => {
        if (!previous) return previous;
        return {
          ...previous,
          items: previous.items.filter((entry) => entry.id !== item.id),
          total: Math.max(0, previous.total - 1),
          open_count: Math.max(0, previous.open_count - (wasOpen ? 1 : 0)),
          done_count: Math.max(0, previous.done_count - (wasOpen ? 0 : 1)),
        };
      });
      if (editingId === item.id) setEditingId(null);
    } catch (err) {
      setError(formatAppError(err, "Could not delete commitment").message);
    }
  };

  const openCount = page?.open_count ?? 0;
  const doneCount = page?.done_count ?? 0;
  const ownerOptions =
    page && ownerFilter && !page.owners.includes(ownerFilter)
      ? [...page.owners, ownerFilter]
      : (page?.owners ?? []);

  const statusOptions: Array<{ value: CommitmentStatus | undefined; label: string }> = [
    { value: "open", label: `Open (${openCount})` },
    { value: "done", label: `Done (${doneCount})` },
    { value: undefined, label: "All" },
  ];

  return (
    <section
      aria-label="Commitments Hub"
      className="flex min-h-0 flex-1 flex-col overflow-y-auto px-4 py-4 lg:px-10"
    >
      <div className="mx-auto flex w-full max-w-3xl flex-col gap-3">
        <header className="flex flex-wrap items-end justify-between gap-2">
          <div>
            <h1 className="font-notes text-title text-ink">Commitments</h1>
            <p className="text-xs text-muted">Every promise made across your meetings.</p>
          </div>
        </header>

        <div className="flex flex-col gap-2 rounded-panel border border-line bg-rail p-2.5">
          <div role="group" aria-label="Status filter" className="flex flex-wrap items-center gap-1">
            {statusOptions.map((option) => {
              const active = statusFilter === option.value;
              return (
                <button
                  key={option.label}
                  type="button"
                  aria-pressed={active}
                  onClick={() => setStatusFilter(option.value)}
                  className={`rounded-control border px-2.5 py-1 text-xs font-medium ${
                    active
                      ? "border-ink bg-ink text-paper"
                      : "border-line bg-paper text-muted hover:text-ink"
                  }`}
                >
                  {option.label}
                </button>
              );
            })}
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <div className="flex items-center gap-1.5">
              <label htmlFor="hub-space-filter" className="text-xs text-muted">
                Space
              </label>
              <select
                id="hub-space-filter"
                value={spaceFilter === null ? "all" : spaceFilter}
                onChange={(event) =>
                  setSpaceFilter(event.target.value === "all" ? null : event.target.value)
                }
                className="max-w-40 rounded-control border border-line bg-paper px-2 py-1 text-xs text-ink"
              >
                <option value="all">All spaces</option>
                <option value="">Vault root</option>
                {spaces.map((space) => (
                  <option key={space.path} value={space.path}>
                    {space.path}
                  </option>
                ))}
              </select>
            </div>

            <div className="flex items-center gap-1.5">
              <label htmlFor="hub-owner-filter" className="text-xs text-muted">
                Owner
              </label>
              <select
                id="hub-owner-filter"
                value={ownerFilter}
                onChange={(event) => setOwnerFilter(event.target.value)}
                className="max-w-40 rounded-control border border-line bg-paper px-2 py-1 text-xs text-ink"
              >
                <option value="">All owners</option>
                {ownerOptions.map((owner) => (
                  <option key={owner} value={owner}>
                    {owner}
                  </option>
                ))}
              </select>
            </div>

            <label htmlFor="hub-query" className="sr-only">
              Search commitments
            </label>
            <input
              id="hub-query"
              type="search"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder="Search commitments"
              className="min-w-40 flex-1 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
            />
          </div>
        </div>

        {error ? (
          <p role="alert" className="text-xs text-record">
            {error}
          </p>
        ) : null}

        {loading && page === null ? (
          <p role="status" className="text-xs text-muted">
            Loading commitments…
          </p>
        ) : page && page.items.length === 0 ? (
          <p className="text-xs text-muted">No commitments match these filters.</p>
        ) : page ? (
          <ul className="space-y-2">
            {page.items.map((item) => {
              const isDone = item.status === "done";
              const isEditing = editingId === item.id;
              const checkboxId = `hub-commitment-${item.id}`;
              return (
                <li
                  key={item.id}
                  className="rounded-control border border-line bg-paper px-3 py-2"
                >
                  <div className="flex items-start gap-2.5">
                    <input
                      id={checkboxId}
                      type="checkbox"
                      checked={isDone}
                      onChange={() => void toggleStatus(item)}
                      className="mt-1 shrink-0"
                    />
                    <div className="min-w-0 flex-1 space-y-1">
                      <label
                        htmlFor={checkboxId}
                        className={`block font-notes text-sm ${
                          isDone ? "text-muted line-through" : "text-ink"
                        }`}
                      >
                        {item.text}
                      </label>

                      {isEditing ? (
                        <form
                          onSubmit={(event) => void commitEdit(item, event)}
                          className="flex flex-wrap items-center gap-1.5"
                        >
                          <label htmlFor={`hub-edit-owner-${item.id}`} className="sr-only">
                            Edit owner
                          </label>
                          <input
                            id={`hub-edit-owner-${item.id}`}
                            type="text"
                            value={editOwner}
                            onChange={(event) => setEditOwner(event.target.value)}
                            placeholder="Owner"
                            className="w-32 rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink placeholder:text-muted"
                          />
                          <label htmlFor={`hub-edit-due-${item.id}`} className="sr-only">
                            Edit due hint
                          </label>
                          <input
                            id={`hub-edit-due-${item.id}`}
                            type="text"
                            value={editDue}
                            onChange={(event) => setEditDue(event.target.value)}
                            placeholder="Due hint"
                            onKeyDown={(event) => {
                              if (event.key === "Escape") setEditingId(null);
                            }}
                            className="w-32 rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink placeholder:text-muted"
                          />
                          <button
                            type="submit"
                            disabled={savingEdit}
                            className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
                          >
                            Save
                          </button>
                          <button
                            type="button"
                            onClick={() => setEditingId(null)}
                            className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                          >
                            Cancel
                          </button>
                        </form>
                      ) : (
                        <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted">
                          {item.owner ? <span>{item.owner}</span> : null}
                          {item.due_hint ? <span>Due: {item.due_hint}</span> : null}
                          {item.meeting_local_only ? (
                            <span className="rounded-control border border-line bg-rail px-1.5 py-0.5 text-xs text-muted">
                              Local-Only
                            </span>
                          ) : null}
                          <button
                            type="button"
                            onClick={() =>
                              void openCommitmentSource(
                                item.meeting_id,
                                item.timestamp_ms,
                                item.meeting_has_audio,
                              )
                            }
                            title={
                              item.meeting_has_audio && item.timestamp_ms !== null
                                ? `Open ${item.meeting_title} and jump to audio at ${formatTimestamp(item.timestamp_ms)}`
                                : `Open ${item.meeting_title}`
                            }
                            aria-label={`Open ${sourceLabel(item)}`}
                            className="max-w-full truncate rounded-control border border-line bg-paper px-1.5 py-0.5 text-xs text-others hover:bg-rail"
                          >
                            {item.meeting_title}
                            {item.timestamp_ms !== null ? (
                              <span className="ml-1 tabular-nums">
                                [{formatTimestamp(item.timestamp_ms)}]
                              </span>
                            ) : null}
                            {item.meeting_has_audio ? (
                              <span className="ml-1 text-muted">· Audio</span>
                            ) : null}
                          </button>
                        </div>
                      )}
                    </div>

                    {!isEditing ? (
                      <div className="flex shrink-0 items-center gap-1.5">
                        <button
                          type="button"
                          onClick={() => beginEdit(item)}
                          className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                        >
                          Edit
                        </button>
                        <button
                          type="button"
                          onClick={() => void removeCommitment(item)}
                          className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-record hover:bg-rail"
                        >
                          Delete
                        </button>
                      </div>
                    ) : null}
                  </div>
                </li>
              );
            })}
          </ul>
        ) : null}

        {page && page.items.length < page.total ? (
          <button
            type="button"
            disabled={loadingMore}
            onClick={() => void loadMore()}
            className="self-center rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
          >
            {loadingMore ? "Loading more…" : "Load more"}
          </button>
        ) : null}
      </div>
    </section>
  );
}
