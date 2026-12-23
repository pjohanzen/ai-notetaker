import { create } from "zustand";
import { formatAppError } from "../lib/errors";
import {
  api,
  COPILOT_MAX_CARDS,
  type AgendaItem,
  type AgendaOwner,
  type AgendaSuggestion,
  type CopilotContext,
  type MarkerKind,
  type MeetingMarker,
  type PriorContextCard,
} from "../types/ipc";
import { useAppStore } from "./appStore";

export function agendaOwnerKey(owner: AgendaOwner): string {
  return owner.kind === "meeting" ? `meeting:${owner.meeting_id}` : `event:${owner.event_id}`;
}

interface CopilotStoreState {
  agendaByOwner: Record<string, AgendaItem[]>;
  loadingAgendaByOwner: Record<string, boolean>;
  agendaError: string | null;

  /** Keyed by meeting_id -> item_id. One suggestion per agenda item. */
  suggestionsByMeeting: Record<string, Record<string, AgendaSuggestion>>;

  markersMeetingId: string | null;
  markers: MeetingMarker[];
  loadingMarkers: boolean;
  markerError: string | null;
  markerNotice: string | null;

  /** Keyed by meeting_id. Always capped at COPILOT_MAX_CARDS. */
  cardsByMeeting: Record<string, PriorContextCard[]>;

  loadAgenda: (owner: AgendaOwner) => Promise<void>;
  addAgendaItem: (owner: AgendaOwner, text: string) => Promise<boolean>;
  updateAgendaItem: (owner: AgendaOwner, id: string, text: string) => Promise<boolean>;
  setAgendaItemChecked: (
    owner: AgendaOwner,
    id: string,
    checked: boolean,
    checkedAtMs: number | null,
  ) => Promise<boolean>;
  deleteAgendaItem: (owner: AgendaOwner, id: string) => Promise<boolean>;

  applyAgendaSuggestion: (suggestion: AgendaSuggestion) => void;
  dismissSuggestion: (meetingId: string, itemId: string) => void;
  clearSuggestions: (meetingId?: string) => void;

  loadMarkers: (meetingId: string) => Promise<void>;
  createMarker: (
    meetingId: string,
    kind: MarkerKind,
    timestampMs: number,
    text: string,
  ) => Promise<MeetingMarker | null>;
  updateMarker: (id: string, text: string) => Promise<boolean>;
  deleteMarker: (id: string) => Promise<boolean>;
  setMarkerNotice: (notice: string | null) => void;

  loadCopilotContext: (meetingId: string) => Promise<void>;
  applyCopilotContext: (payload: CopilotContext) => void;

  resetForTests: () => void;
}

const agendaSeqByKey = new Map<string, number>();
let markersSeq = 0;
let contextSeq = 0;

function sortAgenda(items: AgendaItem[]): AgendaItem[] {
  return items.slice().sort((a, b) => a.position - b.position);
}

function sortMarkers(markers: MeetingMarker[]): MeetingMarker[] {
  return markers.slice().sort((a, b) => a.timestamp_ms - b.timestamp_ms);
}

export const useCopilotStore = create<CopilotStoreState>((set) => ({
  agendaByOwner: {},
  loadingAgendaByOwner: {},
  agendaError: null,

  suggestionsByMeeting: {},

  markersMeetingId: null,
  markers: [],
  loadingMarkers: false,
  markerError: null,
  markerNotice: null,

  cardsByMeeting: {},

  loadAgenda: async (owner) => {
    const key = agendaOwnerKey(owner);
    const seq = (agendaSeqByKey.get(key) ?? 0) + 1;
    agendaSeqByKey.set(key, seq);
    set((state) => ({
      loadingAgendaByOwner: { ...state.loadingAgendaByOwner, [key]: true },
      agendaError: null,
    }));
    try {
      const items = await api.agendaItems(owner);
      if (agendaSeqByKey.get(key) !== seq) return;
      set((state) => ({
        agendaByOwner: {
          ...state.agendaByOwner,
          [key]: Array.isArray(items) ? sortAgenda(items) : [],
        },
        loadingAgendaByOwner: { ...state.loadingAgendaByOwner, [key]: false },
      }));
    } catch (error) {
      if (agendaSeqByKey.get(key) !== seq) return;
      set((state) => ({
        loadingAgendaByOwner: { ...state.loadingAgendaByOwner, [key]: false },
        agendaError: formatAppError(error, "Could not load agenda").message,
      }));
    }
  },

  addAgendaItem: async (owner, text) => {
    const trimmed = text.trim();
    if (!trimmed) return false;
    const key = agendaOwnerKey(owner);
    set({ agendaError: null });
    try {
      const items = await api.addAgendaItem(owner, trimmed);
      set((state) => ({
        agendaByOwner: {
          ...state.agendaByOwner,
          [key]: Array.isArray(items) ? sortAgenda(items) : [],
        },
      }));
      useAppStore.getState().announce("Agenda item added");
      return true;
    } catch (error) {
      set({ agendaError: formatAppError(error, "Could not add agenda item").message });
      return false;
    }
  },

  updateAgendaItem: async (owner, id, text) => {
    const trimmed = text.trim();
    if (!trimmed) return false;
    const key = agendaOwnerKey(owner);
    set({ agendaError: null });
    try {
      const items = await api.updateAgendaItem(id, trimmed);
      set((state) => ({
        agendaByOwner: {
          ...state.agendaByOwner,
          [key]: Array.isArray(items) ? sortAgenda(items) : [],
        },
      }));
      return true;
    } catch (error) {
      set({ agendaError: formatAppError(error, "Could not update agenda item").message });
      return false;
    }
  },

  setAgendaItemChecked: async (owner, id, checked, checkedAtMs) => {
    const key = agendaOwnerKey(owner);
    set({ agendaError: null });
    try {
      const items = await api.setAgendaItemChecked(id, checked, checkedAtMs);
      set((state) => {
        const nextSuggestions = { ...state.suggestionsByMeeting };
        if (checked && owner.kind === "meeting" && nextSuggestions[owner.meeting_id]?.[id]) {
          const updatedForMeeting = { ...nextSuggestions[owner.meeting_id] };
          delete updatedForMeeting[id];
          nextSuggestions[owner.meeting_id] = updatedForMeeting;
        }
        return {
          agendaByOwner: {
            ...state.agendaByOwner,
            [key]: Array.isArray(items) ? sortAgenda(items) : [],
          },
          suggestionsByMeeting: nextSuggestions,
        };
      });
      return true;
    } catch (error) {
      set({ agendaError: formatAppError(error, "Could not update agenda item").message });
      return false;
    }
  },

  deleteAgendaItem: async (owner, id) => {
    const key = agendaOwnerKey(owner);
    set({ agendaError: null });
    try {
      const items = await api.deleteAgendaItem(id);
      set((state) => ({
        agendaByOwner: {
          ...state.agendaByOwner,
          [key]: Array.isArray(items) ? sortAgenda(items) : [],
        },
      }));
      useAppStore.getState().announce("Agenda item deleted");
      return true;
    } catch (error) {
      set({ agendaError: formatAppError(error, "Could not delete agenda item").message });
      return false;
    }
  },

  applyAgendaSuggestion: (suggestion) => {
    set((state) => ({
      suggestionsByMeeting: {
        ...state.suggestionsByMeeting,
        [suggestion.meeting_id]: {
          ...state.suggestionsByMeeting[suggestion.meeting_id],
          [suggestion.item_id]: suggestion,
        },
      },
    }));
  },

  dismissSuggestion: (meetingId, itemId) => {
    set((state) => {
      const existing = state.suggestionsByMeeting[meetingId];
      if (!existing || !existing[itemId]) return {};
      const nextForMeeting = { ...existing };
      delete nextForMeeting[itemId];
      return {
        suggestionsByMeeting: {
          ...state.suggestionsByMeeting,
          [meetingId]: nextForMeeting,
        },
      };
    });
  },

  clearSuggestions: (meetingId) => {
    set((state) => {
      if (!meetingId) {
        return { suggestionsByMeeting: {} };
      }
      if (!state.suggestionsByMeeting[meetingId]) return {};
      const next = { ...state.suggestionsByMeeting };
      delete next[meetingId];
      return { suggestionsByMeeting: next };
    });
  },

  loadMarkers: async (meetingId) => {
    const seq = ++markersSeq;
    set((state) => ({
      loadingMarkers: true,
      markersMeetingId: meetingId,
      markers: state.markersMeetingId === meetingId ? state.markers : [],
      markerError: null,
    }));
    try {
      const list = await api.listMarkers(meetingId);
      if (seq !== markersSeq) return;
      set({
        markers: Array.isArray(list) ? sortMarkers(list) : [],
        loadingMarkers: false,
        markerError: null,
      });
    } catch (error) {
      if (seq !== markersSeq) return;
      set({
        loadingMarkers: false,
        markerError: formatAppError(error, "Could not load markers").message,
      });
    }
  },

  createMarker: async (meetingId, kind, timestampMs, text) => {
    set({ markerError: null, markerNotice: null });
    try {
      const created = await api.createMarker(meetingId, kind, timestampMs, text);
      set((state) => ({
        markers:
          state.markersMeetingId === meetingId
            ? sortMarkers([...state.markers.filter((m) => m.id !== created.id), created])
            : state.markers,
      }));
      return created;
    } catch (error) {
      set({ markerError: formatAppError(error, "Could not create marker").message });
      return null;
    }
  },

  updateMarker: async (id, text) => {
    const trimmed = text.trim();
    if (!trimmed) return false;
    set({ markerError: null });
    try {
      const updated = await api.updateMarker(id, trimmed);
      set((state) => ({
        markers: state.markers.map((m) => (m.id === id ? updated : m)),
      }));
      return true;
    } catch (error) {
      set({ markerError: formatAppError(error, "Could not update marker").message });
      return false;
    }
  },

  deleteMarker: async (id) => {
    set({ markerError: null });
    try {
      await api.deleteMarker(id);
      set((state) => ({
        markers: state.markers.filter((m) => m.id !== id),
      }));
      useAppStore.getState().announce("Marker deleted");
      return true;
    } catch (error) {
      set({ markerError: formatAppError(error, "Could not delete marker").message });
      return false;
    }
  },

  setMarkerNotice: (markerNotice) => set({ markerNotice }),

  loadCopilotContext: async (meetingId) => {
    const seq = ++contextSeq;
    try {
      const ctx = await api.copilotContext(meetingId);
      if (seq !== contextSeq) return;
      const cards = Array.isArray(ctx?.cards) ? ctx.cards.slice(0, COPILOT_MAX_CARDS) : [];
      set((state) => ({
        cardsByMeeting: {
          ...state.cardsByMeeting,
          [meetingId]: cards,
        },
      }));
    } catch {
      // Quiet failure: recall is optional context.
    }
  },

  applyCopilotContext: (payload) => {
    const cards = Array.isArray(payload.cards) ? payload.cards.slice(0, COPILOT_MAX_CARDS) : [];
    set((state) => ({
      cardsByMeeting: {
        ...state.cardsByMeeting,
        [payload.meeting_id]: cards,
      },
    }));
  },

  resetForTests: () => {
    agendaSeqByKey.clear();
    markersSeq = 0;
    contextSeq = 0;
    set({
      agendaByOwner: {},
      loadingAgendaByOwner: {},
      agendaError: null,
      suggestionsByMeeting: {},
      markersMeetingId: null,
      markers: [],
      loadingMarkers: false,
      markerError: null,
      markerNotice: null,
      cardsByMeeting: {},
    });
  },
}));
