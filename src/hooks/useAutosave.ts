import { useEffect } from "react";
import { useAppStore } from "../stores/appStore";

export const AUTOSAVE_DELAY_MS = 500;

export function useAutosave(): void {
  const isDirty = useAppStore((s) => s.isDirty);
  const notesVersion = useAppStore((s) => s.notesVersion);
  const activeMeetingId = useAppStore((s) => s.activeMeetingId);
  const flushRawNotes = useAppStore((s) => s.flushRawNotes);

  useEffect(() => {
    if (!isDirty || !activeMeetingId) {
      return;
    }
    const timer = window.setTimeout(() => {
      void flushRawNotes();
    }, AUTOSAVE_DELAY_MS);
    return () => {
      window.clearTimeout(timer);
    };
  }, [isDirty, notesVersion, activeMeetingId, flushRawNotes]);
}
