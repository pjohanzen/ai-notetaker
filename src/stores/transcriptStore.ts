import { create } from "zustand";
import type { SttStatusEvent, Track, TranscriptSegment } from "../types/ipc";

interface TranscriptStoreState {
  meetingId: string | null;
  segments: TranscriptSegment[];
  latestFinalTextByMeeting: Record<string, string>;
  sttStatus: Partial<Record<Track, SttStatusEvent>>;
  pendingScrollMs: number | null;
  transcriptNotice: string | null;
  setMeetingTranscript: (meetingId: string, segments: TranscriptSegment[]) => void;
  upsertSegment: (segment: TranscriptSegment) => void;
  setSttStatus: (status: SttStatusEvent) => void;
  clearSttStatus: () => void;
  requestScrollTo: (ms: number | null, notice?: string | null) => void;
  clearPendingScroll: () => void;
  clearTranscriptNotice: () => void;
  clear: () => void;
}

const INTERIM_ID_BY_TRACK: Record<Track, string> = {
  me: "interim-me",
  others: "interim-others",
};

/**
 * Pure helper for merging a live transcript segment into the ordered segment list.
 * Interim segments replace their track's existing interim entry in place; final
 * segments clear that track's interim entry and insert/update in `start_ms` order.
 */
export function mergeTranscriptSegment(
  segments: TranscriptSegment[],
  incoming: TranscriptSegment,
): TranscriptSegment[] {
  if (!incoming.is_final) {
    const existingIndex = segments.findIndex(
      (s) => s.id === incoming.id || (!s.is_final && s.track === incoming.track),
    );
    if (existingIndex !== -1) {
      const next = segments.slice();
      next[existingIndex] = incoming;
      return next;
    }
    return [...segments, incoming];
  }

  const interimId = INTERIM_ID_BY_TRACK[incoming.track];
  const withoutInterim = segments.filter(
    (s) => !(s.id === interimId || (!s.is_final && s.track === incoming.track)),
  );
  const existingFinalIndex = withoutInterim.findIndex((s) => s.id === incoming.id);
  if (existingFinalIndex !== -1) {
    const next = withoutInterim.slice();
    next[existingFinalIndex] = incoming;
    next.sort((a, b) => a.start_ms - b.start_ms);
    return next;
  }

  const next = [...withoutInterim, incoming];
  next.sort((a, b) => a.start_ms - b.start_ms);
  return next;
}

export const useTranscriptStore = create<TranscriptStoreState>((set, get) => ({
  meetingId: null,
  segments: [],
  latestFinalTextByMeeting: {},
  sttStatus: {},
  pendingScrollMs: null,
  transcriptNotice: null,

  setMeetingTranscript: (meetingId, segments) => {
    const ordered = segments.slice().sort((a, b) => a.start_ms - b.start_ms);
    let latestFinal = "";
    for (let i = ordered.length - 1; i >= 0; i--) {
      const seg = ordered[i];
      if (seg && seg.is_final && seg.text.trim().length > 0) {
        latestFinal = seg.text.trim();
        break;
      }
    }
    set((state) => ({
      meetingId,
      segments: ordered,
      latestFinalTextByMeeting: latestFinal
        ? { ...state.latestFinalTextByMeeting, [meetingId]: latestFinal }
        : state.latestFinalTextByMeeting,
      // A scroll target and its notice belong to the meeting they were set for.
      ...(state.meetingId === meetingId ? {} : { pendingScrollMs: null, transcriptNotice: null }),
    }));
  },

  upsertSegment: (segment) => {
    const trimmed = segment.is_final ? segment.text.trim() : "";
    const currentMeetingId = get().meetingId;
    if (currentMeetingId !== segment.meeting_id) {
      if (trimmed.length > 0) {
        set((state) => ({
          latestFinalTextByMeeting: {
            ...state.latestFinalTextByMeeting,
            [segment.meeting_id]: trimmed,
          },
        }));
      }
      return;
    }
    set((state) => ({
      segments: mergeTranscriptSegment(state.segments, segment),
      ...(trimmed.length > 0
        ? {
            latestFinalTextByMeeting: {
              ...state.latestFinalTextByMeeting,
              [segment.meeting_id]: trimmed,
            },
          }
        : {}),
    }));
  },

  setSttStatus: (status) => {
    set((state) => ({
      sttStatus: { ...state.sttStatus, [status.track]: status },
    }));
  },

  clearSttStatus: () => set({ sttStatus: {} }),

  requestScrollTo: (pendingScrollMs, notice = null) =>
    set({ pendingScrollMs, transcriptNotice: notice }),

  clearPendingScroll: () => set({ pendingScrollMs: null }),

  clearTranscriptNotice: () => set({ transcriptNotice: null }),

  clear: () =>
    set({
      meetingId: null,
      segments: [],
      latestFinalTextByMeeting: {},
      sttStatus: {},
      pendingScrollMs: null,
      transcriptNotice: null,
    }),
}));
