import type { LevelEvent } from "../types/ipc";

type LevelListener = (event: LevelEvent) => void;

const listeners = new Set<LevelListener>();
let latestElapsedMs = 0;

export function emitAudioLevel(event: LevelEvent): void {
  latestElapsedMs = Math.max(0, event.elapsed_ms);
  for (const listener of listeners) {
    listener(event);
  }
}

export function subscribeAudioLevel(listener: LevelListener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function getLatestElapsedMs(): number {
  return latestElapsedMs;
}

export function setLatestElapsedMs(ms: number): void {
  latestElapsedMs = Math.max(0, ms);
}
