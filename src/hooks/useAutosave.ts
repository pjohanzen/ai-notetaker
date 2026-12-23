import { useEffect } from "react";
import { useAppStore } from "../stores/appStore";

export const AUTOSAVE_DELAY_MS = 500;

export function useAutosave(): void {
  const isDirty = useAppStore((s) => s.isDirty);
  const externalConflict = useAppStore((s) => s.externalConflict);
  const notesVersion = useAppStore((s) => s.notesVersion);
  const activeMeetingId = useAppStore((s) => s.activeMeetingId);
  const flushRawNotes = useAppStore((s) => s.flushRawNotes);

  useEffect(() => {
    if (!isDirty || !activeMeetingId || externalConflict) {
      return;
    }
    const timer = window.setTimeout(() => {
      void flushRawNotes();
    }, AUTOSAVE_DELAY_MS);
    return () => {
      window.clearTimeout(timer);
    };
  }, [isDirty, externalConflict, notesVersion, activeMeetingId, flushRawNotes]);
}
