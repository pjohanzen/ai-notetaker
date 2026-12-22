import { create } from "zustand";
import { seekStartMs } from "../lib/time";

export interface PlayRequest {
  meetingId: string;
  startMs: number;
  seekMs: number;
  endMs: number | null;
  nonce: number;
}

interface PlayerStoreState {
  request: PlayRequest | null;
  playFrom: (meetingId: string, startMs: number, endMs?: number | null) => void;
  clearRequest: () => void;
}

let requestNonce = 0;

export const usePlayerStore = create<PlayerStoreState>((set) => ({
  request: null,

  playFrom: (meetingId, startMs, endMs = null) => {
    requestNonce += 1;
    set({
      request: {
        meetingId,
        startMs,
        seekMs: seekStartMs(startMs),
        endMs: endMs !== null && Number.isFinite(endMs) && endMs > seekStartMs(startMs) ? endMs : null,
        nonce: requestNonce,
      },
    });
  },

  clearRequest: () => set({ request: null }),
}));
