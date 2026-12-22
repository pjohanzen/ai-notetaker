import { create } from "zustand";
import { setLatestElapsedMs } from "../lib/levelBus";
import type { CaptureWarning, RecordingState } from "../types/ipc";

interface RecordingStoreState {
  meetingId: string | null;
  elapsedSec: number;
  warnings: CaptureWarning[];
  applyRecordingState: (state: RecordingState) => void;
  setElapsedFromMs: (ms: number) => void;
  addWarning: (warning: CaptureWarning) => void;
  clearWarnings: () => void;
  reset: () => void;
}

const MAX_WARNINGS = 6;

export const useRecordingStore = create<RecordingStoreState>((set, get) => ({
  meetingId: null,
  elapsedSec: 0,
  warnings: [],

  applyRecordingState: (state) => {
    setLatestElapsedMs(state.elapsed_ms);
    const nextSec = Math.max(0, Math.floor(state.elapsed_ms / 1000));
    const prev = get();
    if (prev.meetingId === state.meeting_id && prev.elapsedSec === nextSec) {
      return;
    }
    set({
      meetingId: state.meeting_id,
      elapsedSec: state.meeting_id ? nextSec : 0,
      warnings: state.meeting_id === prev.meetingId ? prev.warnings : [],
    });
  },

  setElapsedFromMs: (ms) => {
    const nextSec = Math.max(0, Math.floor(ms / 1000));
    if (get().elapsedSec !== nextSec) {
      set({ elapsedSec: nextSec });
    }
  },

  addWarning: (warning) => {
    set((state) => {
      const deduped = state.warnings.filter(
        (w) => !(w.track === warning.track && w.kind === warning.kind),
      );
      return { warnings: [...deduped, warning].slice(-MAX_WARNINGS) };
    });
  },

  clearWarnings: () => set({ warnings: [] }),

  reset: () => {
    setLatestElapsedMs(0);
    set({ meetingId: null, elapsedSec: 0, warnings: [] });
  },
}));
