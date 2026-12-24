import { create } from "zustand";
import { formatAppError } from "../lib/errors";
import { inSpace, spaceLabel, type SpaceFilter } from "../lib/spaces";
import { api, type Meeting, type Space } from "../types/ipc";
import { useAppStore } from "./appStore";
import { useMemoryStore } from "./memoryStore";
import { useRecordingStore } from "./recordingStore";

interface SpacesStoreState {
  spaces: Space[];
  /** `null` shows every meeting, `""` General, a path that Space and the ones below it. */
  filter: SpaceFilter;
  loaded: boolean;
  /** For the Spaces dialog. */
  error: string | null;

  load: () => Promise<void>;
  setFilter: (filter: SpaceFilter) => void;
  /** A meeting the filter hides was opened: show every meeting again. */
  reveal: (space: string) => void;
  handleSpacesChanged: () => Promise<void>;
  create: (path: string) => Promise<Space | null>;
  rename: (path: string, name: string) => Promise<boolean>;
  remove: (path: string) => Promise<boolean>;
  setDefaultRecipe: (path: string, recipeId: string | null) => Promise<boolean>;
  /** Resolves with an error to show, or null once moved. */
  move: (meetingId: string, space: string) => Promise<string | null>;
  clearError: () => void;
  resetForTests: () => void;
}

export const MOVE_WHILE_RECORDING = "Stop the recording to move this meeting.";

let loadSeq = 0;

function isKnown(spaces: Space[], path: string): boolean {
  return spaces.some((s) => s.path === path);
}

/** Moves along a path that starts with `from`, as a renamed folder takes its subfolders. */
function renamedPath(path: string, from: string, to: string): string {
  if (path === from) return to;
  return path.startsWith(`${from}/`) ? `${to}${path.slice(from.length)}` : path;
}

/** The refreshed list says where the open meeting is now. Nothing else of it changes. */
function followOpenMeetingSpace(): void {
  const { activeMeeting, meetings } = useAppStore.getState();
  if (!activeMeeting) return;
  const listed = meetings.find((m) => m.id === activeMeeting.id);
  if (listed && listed.space !== activeMeeting.space) {
    useAppStore.setState({ activeMeeting: { ...activeMeeting, space: listed.space } });
  }
}

export const useSpacesStore = create<SpacesStoreState>((set, get) => ({
  spaces: [],
  filter: null,
  loaded: false,
  error: null,

  load: async () => {
    const seq = ++loadSeq;
    try {
      const list = await api.listSpaces();
      if (seq !== loadSeq) return;
      const spaces = Array.isArray(list) ? list : [];
      const { filter } = get();
      set({
        spaces,
        loaded: true,
        filter: filter && !isKnown(spaces, filter) ? null : filter,
      });
      const askSpace = useMemoryStore.getState().askSpace;
      if (askSpace && !isKnown(spaces, askSpace)) useMemoryStore.getState().setAskSpace(null);
    } catch {
      // Without a vault, or before the backend has Spaces: the sidebar offers only New Space.
      if (seq === loadSeq) set({ loaded: true });
    }
  },

  setFilter: (filter) => set({ filter }),

  reveal: (space) => {
    if (!inSpace(space, get().filter)) set({ filter: null });
  },

  handleSpacesChanged: async () => {
    await Promise.all([get().load(), useAppStore.getState().refreshMeetings()]);
    followOpenMeetingSpace();
  },

  create: async (rawPath) => {
    const path = rawPath.trim();
    if (!path) return null;
    set({ error: null });
    try {
      const space = await api.createSpace(path);
      await get().load();
      useAppStore.getState().announce(`Created ${space.path}`);
      return space;
    } catch (error) {
      set({ error: formatAppError(error, "Could not create the Space").message });
      return null;
    }
  },

  rename: async (path, rawName) => {
    const name = rawName.trim();
    if (!name) return false;
    set({ error: null });
    // Taken first: `spaces-changed` can reload the list before the command answers, and would
    // then drop both to every meeting.
    const filter = get().filter;
    const askSpace = useMemoryStore.getState().askSpace;
    try {
      const renamed = await api.renameSpace(path, name);
      const follow = (space: string | null) =>
        space ? renamedPath(space, path, renamed.path) : space;
      set({ filter: follow(filter) });
      useMemoryStore.getState().setAskSpace(follow(askSpace));
      await Promise.all([get().load(), useAppStore.getState().refreshMeetings()]);
      followOpenMeetingSpace();
      useAppStore.getState().announce(`Renamed to ${renamed.path}`);
      return true;
    } catch (error) {
      set({ error: formatAppError(error, "Could not rename the Space").message });
      return false;
    }
  },

  remove: async (path) => {
    set({ error: null });
    try {
      await api.deleteSpace(path);
      await get().load();
      useAppStore.getState().announce(`Deleted ${path}`);
      return true;
    } catch (error) {
      set({ error: formatAppError(error, "Could not delete the Space").message });
      return false;
    }
  },

  setDefaultRecipe: async (path, recipeId) => {
    set({ error: null });
    try {
      const updated = await api.setSpaceDefaultRecipe(path, recipeId);
      set((state) => ({
        spaces: state.spaces.map((s) => (s.path === path ? updated : s)),
      }));
      return true;
    } catch (error) {
      set({ error: formatAppError(error, "Could not save the recipe").message });
      return false;
    }
  },

  move: async (meetingId, space) => {
    if (useRecordingStore.getState().meetingId === meetingId) return MOVE_WHILE_RECORDING;

    const app = useAppStore.getState;
    const isOpen = () => app().activeMeetingId === meetingId;
    // The notes go with the file, so what is typed must be in it first.
    while (isOpen() && app().isDirty && !app().externalConflict) {
      if (!(await app().flushRawNotes())) break;
    }
    if (isOpen() && app().externalConflict) return "Choose Reload or Keep mine first.";
    if (isOpen() && app().isDirty) {
      return app().saveError ?? "Could not save your notes, so the meeting was not moved.";
    }

    let moved: Meeting;
    try {
      moved = await api.moveMeeting(meetingId, space);
    } catch (error) {
      return formatAppError(error, "Could not move the meeting").message;
    }
    useAppStore.getState().applyMovedMeeting(moved);
    void get().load();
    useAppStore.getState().announce(`Moved to ${spaceLabel(moved.space)}`);
    return null;
  },

  clearError: () => set({ error: null }),

  resetForTests: () => {
    loadSeq = 0;
    set({ spaces: [], filter: null, loaded: false, error: null });
  },
}));
