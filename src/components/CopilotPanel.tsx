import { useEffect, useMemo, useState } from "react";
import { formatMemoryCitationLabel } from "../lib/citationLabels";
import { formatTimestamp } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { useCopilotStore } from "../stores/copilotStore";
import { usePlayerStore } from "../stores/playerStore";
import { useRecordingStore } from "../stores/recordingStore";
import { COPILOT_MAX_CARDS, type MeetingMarker, type PriorContextCard } from "../types/ipc";
import { AgendaList } from "./AgendaList";

const EMPTY_CARDS: PriorContextCard[] = [];

export function CopilotPanel() {
  const activeRail = useAppStore((s) => s.activeRail);
  const activeMeetingId = useAppStore((s) => s.activeMeetingId);
  const settings = useAppStore((s) => s.settings);
  const setCopilotEnabled = useAppStore((s) => s.setCopilotEnabled);
  const openMemoryCitation = useAppStore((s) => s.openMemoryCitation);
  const setConfirmDialog = useAppStore((s) => s.setConfirmDialog);
  const playFrom = usePlayerStore((s) => s.playFrom);

  const recordingMeetingId = useRecordingStore((s) => s.meetingId);
  const targetMeetingId = recordingMeetingId ?? activeMeetingId;
  const isRecordingTarget = recordingMeetingId !== null;
  const copilotEnabled = settings?.copilot_enabled ?? false;

  const suggestions = useCopilotStore((s) =>
    targetMeetingId ? s.suggestionsByMeeting[targetMeetingId] : undefined,
  );
  const markers = useCopilotStore((s) => s.markers);
  const loadingMarkers = useCopilotStore((s) => s.loadingMarkers);
  const markerError = useCopilotStore((s) => s.markerError);
  const markerNotice = useCopilotStore((s) => s.markerNotice);
  const loadMarkers = useCopilotStore((s) => s.loadMarkers);
  const updateMarker = useCopilotStore((s) => s.updateMarker);
  const deleteMarker = useCopilotStore((s) => s.deleteMarker);
  const loadCopilotContext = useCopilotStore((s) => s.loadCopilotContext);
  const rawCards = useCopilotStore((s) =>
    targetMeetingId ? (s.cardsByMeeting[targetMeetingId] ?? EMPTY_CARDS) : EMPTY_CARDS,
  );

  const [turningOn, setTurningOn] = useState(false);
  const [editingMarkerId, setEditingMarkerId] = useState<string | null>(null);
  const [editMarkerText, setEditMarkerText] = useState("");

  const cards = useMemo(() => rawCards.slice(0, COPILOT_MAX_CARDS), [rawCards]);
  const agendaOwner = useMemo(
    () => (targetMeetingId ? ({ kind: "meeting", meeting_id: targetMeetingId } as const) : null),
    [targetMeetingId],
  );

  useEffect(() => {
    if (activeRail !== "copilot" || !targetMeetingId) return;
    void loadMarkers(targetMeetingId);
    if (copilotEnabled && isRecordingTarget) {
      void loadCopilotContext(targetMeetingId);
    }
  }, [activeRail, targetMeetingId, copilotEnabled, isRecordingTarget, loadMarkers, loadCopilotContext]);

  if (activeRail !== "copilot") {
    return null;
  }

  const handleTurnOn = async () => {
    if (turningOn) return;
    setTurningOn(true);
    try {
      await setCopilotEnabled(true);
    } finally {
      setTurningOn(false);
    }
  };

  const beginEditMarker = (marker: MeetingMarker) => {
    setEditingMarkerId(marker.id);
    setEditMarkerText(marker.text);
  };

  const commitEditMarker = async (e: React.FormEvent, id: string) => {
    e.preventDefault();
    const trimmed = editMarkerText.trim();
    if (!trimmed) return;
    const ok = await updateMarker(id, trimmed);
    if (ok) {
      setEditingMarkerId(null);
    }
  };

  return (
    <aside
      aria-label="Co-Pilot"
      className="flex h-full w-64 shrink-0 flex-col border-l border-line bg-rail lg:w-80"
    >
      <div className="flex h-9 shrink-0 items-center justify-between border-b border-line px-3">
        <h2 className="text-xs font-medium text-muted">Co-Pilot</h2>
      </div>

      <div className="min-h-0 flex-1 space-y-5 overflow-y-auto px-3 py-3">
        {!targetMeetingId || !agendaOwner ? (
          <p className="text-xs text-muted">
            Open a meeting or start recording to view its agenda and markers.
          </p>
        ) : (
          <>
            <section className="space-y-2">
              <h3 className="text-xs font-medium text-muted">Agenda</h3>
              <AgendaList
                owner={agendaOwner}
                isRecordingMeeting={isRecordingTarget}
                suggestions={isRecordingTarget ? suggestions : undefined}
              />
            </section>

            <section className="space-y-2 border-t border-line pt-3">
              <h3 className="text-xs font-medium text-muted">Markers</h3>
              {markerError ? (
                <p className="text-xs text-record" role="alert">
                  {markerError}
                </p>
              ) : null}
              {markerNotice ? (
                <p className="text-xs text-muted" role="status">
                  {markerNotice}
                </p>
              ) : null}

              {loadingMarkers && markers.length === 0 ? (
                <p className="text-xs text-muted">Loading markers…</p>
              ) : markers.length === 0 ? (
                <p className="text-xs text-muted">
                  No markers yet. Press ⌘⇧D for a decision or ⌘⇧A for an action item while
                  recording.
                </p>
              ) : (
                <ul className="space-y-2">
                  {markers.map((marker) => {
                    const isEditing = editingMarkerId === marker.id;
                    const kindLabel = marker.kind === "decision" ? "Decision" : "Action item";

                    return (
                      <li
                        key={marker.id}
                        className="space-y-1.5 rounded-control border border-line bg-paper px-2.5 py-2"
                      >
                        <div className="flex items-center justify-between gap-2 text-xs">
                          <span className="font-medium text-ink">{kindLabel}</span>
                          <button
                            type="button"
                            disabled={isRecordingTarget}
                            onClick={() => playFrom(targetMeetingId, marker.timestamp_ms, null)}
                            title={
                              isRecordingTarget
                                ? "Playback is off while recording"
                                : `Play from ${formatTimestamp(marker.timestamp_ms)}`
                            }
                            className="rounded-control px-1 tabular-nums text-others hover:underline disabled:text-muted disabled:no-underline"
                          >
                            {formatTimestamp(marker.timestamp_ms)}
                          </button>
                        </div>

                        {isEditing ? (
                          <form
                            onSubmit={(e) => void commitEditMarker(e, marker.id)}
                            className="space-y-1.5"
                          >
                            <label htmlFor={`marker-edit-${marker.id}`} className="sr-only">
                              Edit marker
                            </label>
                            <input
                              id={`marker-edit-${marker.id}`}
                              type="text"
                              value={editMarkerText}
                              autoFocus
                              onChange={(e) => setEditMarkerText(e.target.value)}
                              onKeyDown={(e) => {
                                if (e.key === "Escape") setEditingMarkerId(null);
                              }}
                              className="w-full rounded-control border border-line bg-paper px-2 py-1 text-xs text-ink"
                            />
                            <div className="flex justify-end gap-1.5">
                              <button
                                type="submit"
                                disabled={!editMarkerText.trim()}
                                className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
                              >
                                Save
                              </button>
                              <button
                                type="button"
                                onClick={() => setEditingMarkerId(null)}
                                className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                              >
                                Cancel
                              </button>
                            </div>
                          </form>
                        ) : (
                          <>
                            <p className="font-notes text-xs text-ink">{marker.text}</p>
                            <div className="flex items-center gap-1.5">
                              <button
                                type="button"
                                onClick={() => beginEditMarker(marker)}
                                className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                              >
                                Edit
                              </button>
                              <button
                                type="button"
                                onClick={() =>
                                  setConfirmDialog({
                                    title: "Delete marker?",
                                    body:
                                      marker.kind === "action"
                                        ? "This removes the marker and the open commitment created from it."
                                        : "This removes the marker from this meeting.",
                                    confirmLabel: "Delete marker",
                                    destructive: true,
                                    onConfirm: async () => {
                                      await deleteMarker(marker.id);
                                      if (marker.kind === "action") {
                                        void useAppStore
                                          .getState()
                                          .handleMeetingInsights({
                                            meeting_id: targetMeetingId,
                                            warning: null,
                                          });
                                      }
                                    },
                                  })
                                }
                                className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-record hover:bg-rail"
                              >
                                Delete
                              </button>
                            </div>
                          </>
                        )}
                      </li>
                    );
                  })}
                </ul>
              )}
            </section>

            {isRecordingTarget || !copilotEnabled ? (
              <section className="space-y-2 border-t border-line pt-3">
                <h3 className="text-xs font-medium text-muted">Related past meetings</h3>
                {!copilotEnabled ? (
                  <div className="space-y-2 rounded-control border border-line bg-paper px-2.5 py-2">
                    <p className="text-xs text-muted">
                      Watches the transcript on this Mac for agenda items and related past
                      meetings. Nothing is sent anywhere.
                    </p>
                    <button
                      type="button"
                      disabled={turningOn || !settings}
                      onClick={() => void handleTurnOn()}
                      className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
                    >
                      {turningOn ? "Turning on…" : "Turn on"}
                    </button>
                  </div>
                ) : cards.length === 0 ? (
                  <p className="text-xs text-muted">
                    Related past meetings appear here as the conversation goes on.
                  </p>
                ) : (
                  <ul className="space-y-2">
                    {cards.map((card, index) => {
                      const { display, aria } = formatMemoryCitationLabel(card.citation);
                      const metaParts: string[] = [];
                      if (card.shared_attendees > 0) {
                        metaParts.push(
                          `Also there: ${card.shared_attendees} ${
                            card.shared_attendees === 1 ? "person" : "people"
                          }`,
                        );
                      }
                      if (card.matched_terms.length > 0) {
                        metaParts.push(card.matched_terms.join(", "));
                      }

                      return (
                        <li
                          key={`${card.citation.meeting_id}-${card.citation.start_ms ?? index}`}
                          className="space-y-1.5 rounded-control border border-line bg-paper px-2.5 py-2"
                        >
                          <button
                            type="button"
                            aria-label={aria}
                            onClick={() =>
                              void openMemoryCitation(card.citation, {
                                allowAudio: !isRecordingTarget,
                              })
                            }
                            className="block max-w-full truncate text-left font-ui text-xs tabular-nums text-others hover:underline"
                          >
                            {display}
                          </button>
                          <p className="font-notes text-xs text-ink">{card.excerpt}</p>
                          {metaParts.length > 0 ? (
                            <p className="text-xs text-muted">{metaParts.join(" · ")}</p>
                          ) : null}
                        </li>
                      );
                    })}
                  </ul>
                )}
              </section>
            ) : null}
          </>
        )}
      </div>
    </aside>
  );
}
