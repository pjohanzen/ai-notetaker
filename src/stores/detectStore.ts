import { create } from "zustand";
import { formatAppError } from "../lib/errors";
import { api, type MeetingDetection } from "../types/ipc";
import { useAppStore } from "./appStore";

interface DetectStoreState {
  detection: MeetingDetection | null;
  loadDetection: () => Promise<void>;
  setDetection: (detection: MeetingDetection) => void;
  clearDetection: (id?: string) => void;
  dismissDetection: (id: string) => Promise<void>;
  snoozeDetection: (id: string) => Promise<void>;
  resetForTests: () => void;
}

/** Goes up with every event, so a slower first read never replaces something newer. */
let changes = 0;
/** The backend sends from more than one thread, so a "cleared" can overtake its "detected". */
let lastClearedId: string | null = null;

export const useDetectStore = create<DetectStoreState>((set, get) => ({
  detection: null,

  loadDetection: async () => {
    try {
      const before = changes;
      const detection = await api.meetingDetection();
      if (changes === before) set({ detection: detection ?? null });
    } catch {
      // Leave detection unset if unavailable (for example, in tests without a mock).
    }
  },

  setDetection: (detection) => {
    if (detection.id === lastClearedId) return;
    changes += 1;
    set({ detection });
  },

  clearDetection: (id) => {
    changes += 1;
    lastClearedId = id ?? lastClearedId;
    if (id === undefined || get().detection?.id === id) {
      set({ detection: null });
    }
  },

  dismissDetection: async (id) => {
    try {
      await api.dismissMeetingDetection(id);
      get().clearDetection(id);
    } catch (error) {
      useAppStore.setState({
        noticeError: formatAppError(error, "Could not dismiss meeting prompt").message,
      });
    }
  },

  snoozeDetection: async (id) => {
    try {
      await api.snoozeMeetingDetection(id);
      get().clearDetection(id);
    } catch (error) {
      useAppStore.setState({
        noticeError: formatAppError(error, "Could not snooze meeting prompt").message,
      });
    }
  },

  resetForTests: () => {
    lastClearedId = null;
    set({ detection: null });
  },
}));
