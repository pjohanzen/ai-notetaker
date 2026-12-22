import { create } from "zustand";
import { toAnchorDrafts } from "../lib/anchors";
import { formatAppError } from "../lib/errors";
import {
  api,
  isAppError,
  type AnchorDraft,
  type ImportProgress,
  type Meeting,
  type PermissionReport,
  type PrivacyPane,
  type SecretId,
  type SecretsStatus,
  type Settings,
} from "../types/ipc";
import { usePlayerStore } from "./playerStore";
import { useRecordingStore } from "./recordingStore";
import { useTranscriptStore } from "./transcriptStore";

export type NotesTab = "notes" | "enhanced";
export type SaveStatus = "idle" | "saving" | "saved" | "error";

export interface PermissionDialogState {
  missing: PrivacyPane[];
  message: string;
}

export interface ConfirmDialogState {
  title: string;
  body: string;
  confirmLabel: string;
  onConfirm: () => Promise<void>;
}

interface AppStoreState {
  bootstrapped: boolean;
  loadingMeetings: boolean;
  loadingMeetingDetail: boolean;

  settings: Settings | null;
  secretsStatus: SecretsStatus | null;
  permissions: PermissionReport | null;

  meetings: Meeting[];
  activeMeetingId: string | null;
  activeMeeting: Meeting | null;
  rawNotes: string;
  enhancedNotes: string | null;
  anchors: AnchorDraft[];
  notesVersion: number;
  isDirty: boolean;
  saveStatus: SaveStatus;
  saveError: string | null;

  importProgress: Record<string, ImportProgress>;
  activeTab: NotesTab;
  transcriptOpen: boolean;
  settingsOpen: boolean;
  permissionDialog: PermissionDialogState | null;
  confirmDialog: ConfirmDialogState | null;
  isEnhancing: boolean;
  isRecordingActionPending: boolean;
  noticeError: string | null;
  liveAnnouncement: string;

  bootstrap: () => Promise<void>;
  refreshMeetings: () => Promise<void>;
  selectMeeting: (id: string, seekStartMs?: number | null) => Promise<void>;
  renameMeeting: (id: string, title: string) => Promise<void>;
  deleteMeeting: (id: string) => Promise<void>;
  purgeAudio: (id: string) => Promise<void>;

  updateRawNotes: (rawNotes: string, anchors: AnchorDraft[]) => void;
  flushRawNotes: () => Promise<boolean>;

  enhanceNotes: (id: string) => Promise<void>;
  startRecording: (title?: string | null) => Promise<void>;
  stopRecording: () => Promise<void>;
  importAudio: (path: string) => Promise<void>;
  handleImportProgress: (progress: ImportProgress) => Promise<void>;

  saveSettings: (settings: Settings) => Promise<boolean>;
  setSecret: (id: SecretId, value: string | null) => Promise<boolean>;
  openPrivacySettings: (pane: PrivacyPane) => Promise<void>;
  retryPermissions: () => Promise<void>;

  setActiveTab: (tab: NotesTab) => void;
  toggleTranscript: () => void;
  setSettingsOpen: (open: boolean) => void;
  dismissPermissionDialog: () => void;
  setConfirmDialog: (dialog: ConfirmDialogState | null) => void;
  dismissNoticeError: () => void;
  announce: (message: string) => void;
  resetForTests: () => void;
}

let saveChain: Promise<boolean> = Promise.resolve(true);
let openMeetingSeq = 0;

function sortMeetingsNewestFirst(meetings: Meeting[]): Meeting[] {
  return meetings.slice().sort((a, b) => b.created_at.localeCompare(a.created_at));
}

function upsertMeeting(meetings: Meeting[], meeting: Meeting): Meeting[] {
  const without = meetings.filter((m) => m.id !== meeting.id);
  return sortMeetingsNewestFirst([meeting, ...without]);
}

function missingPermissionsFromReport(report: PermissionReport): PrivacyPane[] {
  const missing: PrivacyPane[] = [];
  if (report.microphone === "denied") missing.push("microphone");
  if (report.system_audio === "denied") missing.push("system_audio");
  return missing;
}

export const useAppStore = create<AppStoreState>((set, get) => ({
  bootstrapped: false,
  loadingMeetings: false,
  loadingMeetingDetail: false,

  settings: null,
  secretsStatus: null,
  permissions: null,

  meetings: [],
  activeMeetingId: null,
  activeMeeting: null,
  rawNotes: "",
  enhancedNotes: null,
  anchors: [],
  notesVersion: 0,
  isDirty: false,
  saveStatus: "idle",
  saveError: null,

  importProgress: {},
  activeTab: "notes",
  transcriptOpen: true,
  settingsOpen: false,
  permissionDialog: null,
  confirmDialog: null,
  isEnhancing: false,
  isRecordingActionPending: false,
  noticeError: null,
  liveAnnouncement: "",

  bootstrap: async () => {
    set({ loadingMeetings: true, noticeError: null });
    const [settingsRes, secretsRes, permsRes, meetingsRes, recRes] = await Promise.allSettled([
      api.getSettings(),
      api.secretsStatus(),
      api.getPermissions(),
      api.listMeetings(),
      api.recordingState(),
    ]);

    const errors: string[] = [];

    const settings = settingsRes.status === "fulfilled" ? settingsRes.value : null;
    if (settingsRes.status === "rejected") {
      errors.push(formatAppError(settingsRes.reason, "Could not load settings").message);
    }

    const secretsStatus = secretsRes.status === "fulfilled" ? secretsRes.value : null;
    if (secretsRes.status === "rejected" && settingsRes.status === "fulfilled") {
      errors.push(formatAppError(secretsRes.reason, "Could not check saved API keys").message);
    }

    const permissions = permsRes.status === "fulfilled" ? permsRes.value : null;
    const meetings =
      meetingsRes.status === "fulfilled" ? sortMeetingsNewestFirst(meetingsRes.value) : [];
    if (meetingsRes.status === "rejected" && settingsRes.status === "fulfilled") {
      errors.push(formatAppError(meetingsRes.reason, "Could not load meetings").message);
    }

    if (recRes.status === "fulfilled") {
      useRecordingStore.getState().applyRecordingState(recRes.value);
    }

    const permissionDialog =
      permissions && missingPermissionsFromReport(permissions).length > 0
        ? {
            missing: missingPermissionsFromReport(permissions),
            message:
              "Recording needs the permissions listed below. Enable them in System Settings, then try again.",
          }
        : null;

    set({
      bootstrapped: true,
      loadingMeetings: false,
      settings,
      secretsStatus,
      permissions,
      meetings,
      permissionDialog,
      noticeError: errors[0] ?? null,
    });

    const activeRecId = useRecordingStore.getState().meetingId;
    if (activeRecId) {
      await get().selectMeeting(activeRecId);
    }
  },

  refreshMeetings: async () => {
    set({ loadingMeetings: true });
    try {
      const meetings = sortMeetingsNewestFirst(await api.listMeetings());
      set({ meetings, loadingMeetings: false });
    } catch (error) {
      set({
        loadingMeetings: false,
        noticeError: formatAppError(error, "Could not load meetings").message,
      });
    }
  },

  selectMeeting: async (id, seekMs = null) => {
    const current = get();
    if (current.activeMeetingId === id && current.activeMeeting !== null) {
      if (seekMs !== null) {
        usePlayerStore.getState().playFrom(id, seekMs, null);
      }
      return;
    }

    if (current.isDirty && current.activeMeetingId) {
      await get().flushRawNotes();
    }

    const seq = ++openMeetingSeq;
    set({
      activeMeetingId: id,
      loadingMeetingDetail: true,
      noticeError: null,
      saveError: null,
      saveStatus: "idle",
      activeTab: "notes",
    });

    try {
      const detail = await api.getMeeting(id);
      if (seq !== openMeetingSeq) return;

      useTranscriptStore.getState().setMeetingTranscript(detail.meeting.id, detail.segments);
      set((state) => ({
        meetings: upsertMeeting(state.meetings, detail.meeting),
        activeMeetingId: detail.meeting.id,
        activeMeeting: detail.meeting,
        rawNotes: detail.raw_notes,
        enhancedNotes: detail.enhanced_notes,
        anchors: toAnchorDrafts(detail.anchors),
        isDirty: false,
        saveStatus: "idle",
        loadingMeetingDetail: false,
      }));

      if (seekMs !== null) {
        usePlayerStore.getState().playFrom(detail.meeting.id, seekMs, null);
      }
    } catch (error) {
      if (seq !== openMeetingSeq) return;
      set({
        loadingMeetingDetail: false,
        noticeError: formatAppError(error, "Could not open meeting").message,
      });
    }
  },

  renameMeeting: async (id, title) => {
    const trimmed = title.trim();
    if (!trimmed) return;
    try {
      const updated = await api.renameMeeting(id, trimmed);
      set((state) => ({
        meetings: upsertMeeting(state.meetings, updated),
        activeMeeting: state.activeMeetingId === id ? updated : state.activeMeeting,
        liveAnnouncement: `Renamed meeting to ${updated.title}`,
      }));
    } catch (error) {
      set({ noticeError: formatAppError(error, "Could not rename meeting").message });
    }
  },

  deleteMeeting: async (id) => {
    try {
      await api.deleteMeeting(id);
      set((state) => {
        const remaining = state.meetings.filter((m) => m.id !== id);
        const deletedActive = state.activeMeetingId === id;
        if (deletedActive) {
          useTranscriptStore.getState().clear();
          usePlayerStore.getState().clearRequest();
        }
        return {
          meetings: remaining,
          activeMeetingId: deletedActive ? null : state.activeMeetingId,
          activeMeeting: deletedActive ? null : state.activeMeeting,
          rawNotes: deletedActive ? "" : state.rawNotes,
          enhancedNotes: deletedActive ? null : state.enhancedNotes,
          anchors: deletedActive ? [] : state.anchors,
          isDirty: deletedActive ? false : state.isDirty,
          saveStatus: deletedActive ? "idle" : state.saveStatus,
          liveAnnouncement: "Meeting deleted",
        };
      });
    } catch (error) {
      set({ noticeError: formatAppError(error, "Could not delete meeting").message });
    }
  },

  purgeAudio: async (id) => {
    try {
      const updated = await api.purgeAudio(id);
      set((state) => ({
        meetings: upsertMeeting(state.meetings, updated),
        activeMeeting: state.activeMeetingId === id ? updated : state.activeMeeting,
        liveAnnouncement: "Audio recording deleted",
      }));
    } catch (error) {
      set({ noticeError: formatAppError(error, "Could not delete audio").message });
    }
  },

  updateRawNotes: (rawNotes, anchors) => {
    set((state) => ({
      rawNotes,
      anchors,
      notesVersion: state.notesVersion + 1,
      isDirty: true,
      saveStatus: state.saveStatus === "error" ? "idle" : state.saveStatus,
      saveError: null,
    }));
  },

  flushRawNotes: () => {
    const state = get();
    if (!state.activeMeetingId || !state.isDirty) {
      return saveChain;
    }

    const meetingId = state.activeMeetingId;
    const rawNotes = state.rawNotes;
    const anchors = state.anchors;
    const version = state.notesVersion;

    set({ saveStatus: "saving", saveError: null });

    const run = async (): Promise<boolean> => {
      try {
        await api.saveRawNotes(meetingId, rawNotes, anchors);
        set((latest) => {
          if (latest.activeMeetingId !== meetingId) {
            return {};
          }
          const stillLatest = latest.notesVersion === version;
          return {
            isDirty: stillLatest ? false : latest.isDirty,
            saveStatus: stillLatest ? "saved" : latest.saveStatus,
            saveError: null,
          };
        });
        return true;
      } catch (error) {
        const message = formatAppError(error, "Could not save notes").message;
        set((latest) =>
          latest.activeMeetingId === meetingId
            ? { saveStatus: "error", saveError: message }
            : {},
        );
        return false;
      }
    };

    const next = saveChain.then(run, run);
    saveChain = next;
    return next;
  },

  enhanceNotes: async (id) => {
    if (get().isEnhancing) return;
    if (get().activeMeetingId === id && get().isDirty) {
      const saved = await get().flushRawNotes();
      if (!saved) return;
    }

    set({ isEnhancing: true, noticeError: null, liveAnnouncement: "Enhancing notes" });
    try {
      const detail = await api.enhanceNotes(id);
      // Never overwrite raw notes or anchors from the enhance response.
      set((state) => ({
        isEnhancing: false,
        meetings: upsertMeeting(state.meetings, detail.meeting),
        activeMeeting: state.activeMeetingId === id ? detail.meeting : state.activeMeeting,
        enhancedNotes: state.activeMeetingId === id ? detail.enhanced_notes : state.enhancedNotes,
        activeTab: state.activeMeetingId === id ? "enhanced" : state.activeTab,
        liveAnnouncement: "Enhanced notes ready",
      }));
    } catch (error) {
      set({
        isEnhancing: false,
        noticeError: formatAppError(error, "Could not enhance notes").message,
        liveAnnouncement: "Could not enhance notes",
      });
    }
  },

  startRecording: async (title = null) => {
    if (get().isRecordingActionPending) return;
    set({ isRecordingActionPending: true, noticeError: null });

    try {
      if (get().activeMeetingId && get().isDirty) {
        await get().flushRawNotes();
      }
      const meeting = await api.startRecording(title);
      useRecordingStore.getState().applyRecordingState({ meeting_id: meeting.id, elapsed_ms: 0 });
      useTranscriptStore.getState().clearSttStatus();
      useTranscriptStore.getState().setMeetingTranscript(meeting.id, []);
      set((state) => ({
        isRecordingActionPending: false,
        meetings: upsertMeeting(state.meetings, meeting),
        activeMeetingId: meeting.id,
        activeMeeting: meeting,
        rawNotes: "",
        enhancedNotes: null,
        anchors: [],
        isDirty: false,
        saveStatus: "idle",
        activeTab: "notes",
        permissionDialog: null,
        liveAnnouncement: "Recording started",
      }));
    } catch (error) {
      if (isAppError(error) && error.kind === "microphone_denied") {
        set({
          isRecordingActionPending: false,
          permissionDialog: {
            missing: ["microphone"],
            message: error.message || "Microphone access is required to record your voice.",
          },
        });
        return;
      }
      if (isAppError(error) && error.kind === "system_audio_denied") {
        set({
          isRecordingActionPending: false,
          permissionDialog: {
            missing: ["system_audio"],
            message: error.message || "System audio access is required to capture other participants.",
          },
        });
        return;
      }
      if (isAppError(error) && error.kind === "vault_missing") {
        set({
          isRecordingActionPending: false,
          noticeError: formatAppError(error, "Could not start recording").message,
        });
        return;
      }
      set({
        isRecordingActionPending: false,
        noticeError: formatAppError(error, "Could not start recording").message,
      });
    }
  },

  stopRecording: async () => {
    if (get().isRecordingActionPending) return;
    set({ isRecordingActionPending: true, noticeError: null });
    try {
      if (get().isDirty) {
        await get().flushRawNotes();
      }
      const meeting = await api.stopRecording();
      useRecordingStore.getState().applyRecordingState({ meeting_id: null, elapsed_ms: 0 });
      set((state) => ({
        isRecordingActionPending: false,
        meetings: upsertMeeting(state.meetings, meeting),
        activeMeeting: state.activeMeetingId === meeting.id ? meeting : state.activeMeeting,
        liveAnnouncement: "Recording stopped",
      }));
    } catch (error) {
      set({
        isRecordingActionPending: false,
        noticeError: formatAppError(error, "Could not stop recording").message,
      });
    }
  },

  importAudio: async (path) => {
    set({ noticeError: null });
    try {
      const meeting = await api.importAudio(path);
      set((state) => ({
        meetings: upsertMeeting(state.meetings, meeting),
        importProgress: {
          ...state.importProgress,
          [meeting.id]: {
            meeting_id: meeting.id,
            stage: "converting",
            message: "Preparing audio",
          },
        },
        liveAnnouncement: `Importing ${meeting.title}`,
      }));
    } catch (error) {
      set({ noticeError: formatAppError(error, "Could not import audio").message });
    }
  },

  handleImportProgress: async (progress) => {
    set((state) => ({
      importProgress: {
        ...state.importProgress,
        [progress.meeting_id]: progress,
      },
    }));

    if (progress.stage === "done") {
      set({ liveAnnouncement: "Audio import finished" });
      await get().refreshMeetings();
      if (get().activeMeetingId === progress.meeting_id) {
        try {
          const detail = await api.getMeeting(progress.meeting_id);
          if (get().activeMeetingId === progress.meeting_id) {
            useTranscriptStore.getState().setMeetingTranscript(detail.meeting.id, detail.segments);
            set((state) => ({
              meetings: upsertMeeting(state.meetings, detail.meeting),
              activeMeeting: detail.meeting,
              enhancedNotes: detail.enhanced_notes,
            }));
          }
        } catch {
          // Keep current state; refreshMeetings already reported any storage error.
        }
      }
    } else if (progress.stage === "failed") {
      set({
        noticeError: progress.message || "Audio import failed. Check the file format and try again.",
        liveAnnouncement: "Audio import failed",
      });
    }
  },

  saveSettings: async (settings) => {
    set({ noticeError: null });
    try {
      const saved = await api.saveSettings(settings);
      set({ settings: saved, liveAnnouncement: "Settings saved" });
      await get().refreshMeetings();
      return true;
    } catch (error) {
      set({ noticeError: formatAppError(error, "Could not save settings").message });
      return false;
    }
  },

  setSecret: async (id, value) => {
    set({ noticeError: null });
    try {
      const status = await api.setSecret(id, value);
      set({
        secretsStatus: status,
        liveAnnouncement: value === null ? "API key removed" : "API key saved",
      });
      return true;
    } catch (error) {
      set({ noticeError: formatAppError(error, "Could not update API key").message });
      return false;
    }
  },

  openPrivacySettings: async (pane) => {
    try {
      await api.openPrivacySettings(pane);
    } catch (error) {
      set({ noticeError: formatAppError(error, "Could not open System Settings").message });
    }
  },

  retryPermissions: async () => {
    try {
      const report = await api.requestPermissions();
      const missing = missingPermissionsFromReport(report);
      set({
        permissions: report,
        permissionDialog:
          missing.length > 0
            ? {
                missing,
                message:
                  "Some permissions are still turned off. Enable them in System Settings, then try again.",
              }
            : null,
        liveAnnouncement: missing.length === 0 ? "Permissions granted" : "Permissions still missing",
      });
    } catch (error) {
      set({ noticeError: formatAppError(error, "Could not check permissions").message });
    }
  },

  setActiveTab: (activeTab) => set({ activeTab }),
  toggleTranscript: () => set((state) => ({ transcriptOpen: !state.transcriptOpen })),
  setSettingsOpen: (settingsOpen) => set({ settingsOpen }),
  dismissPermissionDialog: () => set({ permissionDialog: null }),
  setConfirmDialog: (confirmDialog) => set({ confirmDialog }),
  dismissNoticeError: () => set({ noticeError: null }),
  announce: (liveAnnouncement) => set({ liveAnnouncement }),

  resetForTests: () => {
    saveChain = Promise.resolve(true);
    openMeetingSeq = 0;
    useRecordingStore.getState().reset();
    useTranscriptStore.getState().clear();
    usePlayerStore.getState().clearRequest();
    set({
      bootstrapped: false,
      loadingMeetings: false,
      loadingMeetingDetail: false,
      settings: null,
      secretsStatus: null,
      permissions: null,
      meetings: [],
      activeMeetingId: null,
      activeMeeting: null,
      rawNotes: "",
      enhancedNotes: null,
      anchors: [],
      notesVersion: 0,
      isDirty: false,
      saveStatus: "idle",
      saveError: null,
      importProgress: {},
      activeTab: "notes",
      transcriptOpen: true,
      settingsOpen: false,
      permissionDialog: null,
      confirmDialog: null,
      isEnhancing: false,
      isRecordingActionPending: false,
      noticeError: null,
      liveAnnouncement: "",
    });
  },
}));
