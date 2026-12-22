import { create } from "zustand";
import { formatAppError } from "../lib/errors";
import {
  api,
  isAppError,
  type CalendarEvent,
  type MeetingBrief,
  type PermissionState,
} from "../types/ipc";

interface AgendaStoreState {
  permission: PermissionState | null;
  events: CalendarEvent[];
  loadingEvents: boolean;
  eventsError: string | null;

  selectedEventId: string | null;
  activeBrief: MeetingBrief | null;
  loadingBrief: boolean;
  briefError: string | null;

  readyBrief: MeetingBrief | null;

  refreshCalendar: () => Promise<void>;
  requestAccess: () => Promise<void>;
  openBrief: (eventId: string) => Promise<void>;
  openReadyBrief: () => void;
  closeBrief: () => void;
  setReadyBrief: (brief: MeetingBrief) => void;
  /** With an id, only when the brief is for that event. */
  dismissReadyBrief: (eventId?: string) => void;
  syncCommitmentStatus: (id: string, status: "open" | "done") => void;
  resetForTests: () => void;
}

let calendarSeq = 0;
let briefSeq = 0;

export const useAgendaStore = create<AgendaStoreState>((set, get) => ({
  permission: null,
  events: [],
  loadingEvents: false,
  eventsError: null,

  selectedEventId: null,
  activeBrief: null,
  loadingBrief: false,
  briefError: null,

  readyBrief: null,

  refreshCalendar: async () => {
    const seq = ++calendarSeq;
    set({ loadingEvents: true, eventsError: null });

    try {
      const permission = await api.getCalendarPermission();
      if (seq !== calendarSeq) return;

      if (permission !== "granted") {
        set({ permission, events: [], loadingEvents: false, eventsError: null });
        return;
      }

      const events = await api.upcomingEvents();
      if (seq !== calendarSeq) return;
      set({
        permission,
        events: Array.isArray(events) ? events : [],
        loadingEvents: false,
        eventsError: null,
      });
    } catch (error) {
      if (seq !== calendarSeq) return;
      if (isAppError(error) && error.kind === "calendar_denied") {
        set({ permission: "denied", events: [], loadingEvents: false, eventsError: null });
        return;
      }
      set({
        loadingEvents: false,
        eventsError: formatAppError(error, "Could not load upcoming events").message,
      });
    }
  },

  requestAccess: async () => {
    set({ eventsError: null });
    try {
      const permission = await api.requestCalendarPermission();
      set({ permission });
      if (permission === "granted") {
        await get().refreshCalendar();
      }
    } catch (error) {
      set({
        eventsError: formatAppError(error, "Could not request calendar access").message,
      });
    }
  },

  openBrief: async (eventId) => {
    const seq = ++briefSeq;
    set({
      selectedEventId: eventId,
      loadingBrief: true,
      briefError: null,
    });

    try {
      const brief = await api.eventBrief(eventId);
      if (seq !== briefSeq) return;
      set({ activeBrief: brief, loadingBrief: false, briefError: null });
    } catch (error) {
      if (seq !== briefSeq) return;
      set({
        activeBrief: null,
        loadingBrief: false,
        briefError: formatAppError(error, "Could not load meeting brief").message,
      });
    }
  },

  openReadyBrief: () => {
    const brief = get().readyBrief;
    if (!brief) return;
    briefSeq += 1;
    set({
      selectedEventId: brief.event.id,
      activeBrief: brief,
      loadingBrief: false,
      briefError: null,
    });
  },

  closeBrief: () => {
    briefSeq += 1;
    set({
      selectedEventId: null,
      activeBrief: null,
      loadingBrief: false,
      briefError: null,
    });
  },

  setReadyBrief: (brief) => set({ readyBrief: brief }),
  dismissReadyBrief: (eventId) =>
    set((state) =>
      eventId === undefined || state.readyBrief?.event.id === eventId ? { readyBrief: null } : {},
    ),

  syncCommitmentStatus: (id, status) => {
    set((state) => {
      const updateBrief = (brief: MeetingBrief | null): MeetingBrief | null => {
        if (!brief) return null;
        if (!brief.open_commitments.some((c) => c.id === id)) return brief;
        return {
          ...brief,
          open_commitments: brief.open_commitments.map((c) =>
            c.id === id ? { ...c, status } : c,
          ),
        };
      };
      return {
        activeBrief: updateBrief(state.activeBrief),
        readyBrief: updateBrief(state.readyBrief),
      };
    });
  },

  resetForTests: () => {
    calendarSeq = 0;
    briefSeq = 0;
    set({
      permission: null,
      events: [],
      loadingEvents: false,
      eventsError: null,
      selectedEventId: null,
      activeBrief: null,
      loadingBrief: false,
      briefError: null,
      readyBrief: null,
    });
  },
}));
