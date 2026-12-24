import { create } from "zustand";
import { formatAppError } from "../lib/errors";
import { api, type InboxImport, type InboxStatus } from "../types/ipc";

interface InboxStoreState {
  status: InboxStatus | null;
  importingExisting: boolean;
  error: string | null;
  /** The failure the person dismissed, so that only a newer one shows again. */
  dismissedFailure: string | null;
  load: () => Promise<void>;
  applyStatus: (status: InboxStatus) => void;
  importExisting: () => Promise<void>;
  dismissFailure: () => void;
  resetForTests: () => void;
}

/** Failures from before this start are old news; the Settings list still shows them. */
let startedAtMs = Date.now();
let statusSeq = 0;

function failureKey(item: InboxImport): string {
  return `${item.file_name}\u0000${item.created_at}`;
}

/** The newest file that failed since the app started, unless it was dismissed. */
export function latestInboxFailure(
  status: InboxStatus | null,
  dismissed: string | null,
): InboxImport | null {
  const failed = status?.recent.find(
    (item) => item.state === "failed" && new Date(item.created_at).getTime() >= startedAtMs,
  );
  return failed && failureKey(failed) !== dismissed ? failed : null;
}

export const useInboxStore = create<InboxStoreState>((set, get) => ({
  status: null,
  importingExisting: false,
  error: null,
  dismissedFailure: null,

  load: async () => {
    const seq = ++statusSeq;
    try {
      const status = await api.inboxStatus();
      if (seq === statusSeq && status) set({ status });
    } catch {
      // Not available yet: Settings shows nothing of the live state.
    }
  },

  applyStatus: (status) => {
    // An event is newer than any read still on its way.
    statusSeq += 1;
    set({ status });
  },

  importExisting: async () => {
    if (get().importingExisting) return;
    set({ importingExisting: true, error: null });
    try {
      get().applyStatus(await api.importExistingInboxFiles());
    } catch (error) {
      set({ error: formatAppError(error, "Could not import the files").message });
    } finally {
      set({ importingExisting: false });
    }
  },

  dismissFailure: () => {
    const failed = latestInboxFailure(get().status, get().dismissedFailure);
    if (failed) set({ dismissedFailure: failureKey(failed) });
  },

  resetForTests: () => {
    startedAtMs = Date.now();
    statusSeq = 0;
    set({ status: null, importingExisting: false, error: null, dismissedFailure: null });
  },
}));
