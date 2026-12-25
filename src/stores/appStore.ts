import { create } from "zustand";
import { toAnchorDrafts } from "../lib/anchors";
import { formatAppError } from "../lib/errors";
import { buildCloudBlockedBody } from "../lib/privacy";
import {
  api,
  isAppError,
  REPLAY_LEAD_IN_MS,
  type AnchorDraft,
  type Attendee,
  type ImportProgress,
  type LineOrigin,
  type Meeting,
  type MeetingInsights,
  type MeetingSpeaker,
  type MemoryCitation,
  type OutsideRecording,
  type PermissionReport,
  type PrivacyPane,
  type RetranscribeOptions,
  type SecretId,
  type SecretsStatus,
  type Settings,
  type Speaker,
  type SpeakerTarget,
  type VaultMeetingUpdated,
  type VaultStatus,
} from "../types/ipc";
import { useAgendaStore } from "./agendaStore";
import { useCopilotStore } from "./copilotStore";
import { useDetectStore } from "./detectStore";
import { useInboxStore } from "./inboxStore";
import { useMemoryStore } from "./memoryStore";
import { useModelStore } from "./modelStore";
import { usePlayerStore } from "./playerStore";
import { useRecordingStore } from "./recordingStore";
import { useSpacesStore } from "./spacesStore";
import { useTranscriptStore } from "./transcriptStore";
import { useWorkflowStore } from "./workflowStore";

export type NotesTab = "notes" | "enhanced" | "commitments" | "recipes";
export type RightRail = "transcript" | "memory" | "copilot" | null;
/** The meeting workspace, or the cross-meeting Commitments Hub. */
export type ActiveView = "meeting" | "commitments_hub";
export type SettingsTab =
  | "general"
  | "transcription"
  | "ai"
  | "people"
  | "integrations"
  | "health";
export type SaveStatus = "idle" | "saving" | "saved" | "error";

export interface PermissionDialogState {
  missing: PrivacyPane[];
  message: string;
}

export interface StartRecordingOptions {
  /** Opens the event's call once the recording runs. */
  join?: boolean;
  /** Where the meeting goes. Left out: the Space the sidebar shows. */
  space?: string | null;
}

export interface ConfirmDialogState {
  title: string;
  body: string;
  confirmLabel: string;
  destructive?: boolean;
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
  savedRawNotes: string;
  externalConflict: boolean;
  enhancedNotes: string | null;
  enhancedOrigins: LineOrigin[];
  anchors: AnchorDraft[];
  speakers: MeetingSpeaker[];
  attendees: Attendee[];
  knownSpeakers: Speaker[];
  notesVersion: number;
  /** Goes up when text from disk takes the place of the text on screen. */
  notesReloads: number;
  isDirty: boolean;
  saveStatus: SaveStatus;
  saveError: string | null;

  importProgress: Record<string, ImportProgress>;
  activeTab: NotesTab;
  activeRail: RightRail;
  activeView: ActiveView;
  commandPaletteOpen: boolean;
  settingsOpen: boolean;
  settingsTab: SettingsTab;
  permissionDialog: PermissionDialogState | null;
  confirmDialog: ConfirmDialogState | null;
  spacesDialogOpen: boolean;
  /** The meeting the Move dialog is open for. */
  moveMeetingId: string | null;
  /** The meeting the Transcribe again dialog is open for. */
  retranscribeMeetingId: string | null;
  /** The meeting currently being transcribed again. */
  retranscribingMeetingId: string | null;
  vaultStatus: VaultStatus | null;
  isEnhancing: boolean;
  isRecordingActionPending: boolean;
  noticeError: string | null;
  insightWarning: string | null;
  speakerError: string | null;
  liveAnnouncement: string;

  bootstrap: () => Promise<void>;
  refreshMeetings: () => Promise<void>;
  selectMeeting: (id: string, seekStartMs?: number | null) => Promise<void>;
  renameMeeting: (id: string, title: string) => Promise<void>;
  deleteMeeting: (id: string) => Promise<void>;
  purgeAudio: (id: string) => Promise<void>;

  updateRawNotes: (rawNotes: string, anchors: AnchorDraft[]) => void;
  flushRawNotes: () => Promise<boolean>;
  leaveNotes: (leaveAnyway: () => void) => Promise<boolean>;
  reloadActiveMeetingFromDisk: () => Promise<void>;
  keepMyRawNotes: () => Promise<boolean>;
  flushBeforeQuit: (token: number) => Promise<void>;

  enhanceNotes: (id: string, allowCloud?: boolean) => Promise<void>;
  startRecording: (
    title?: string | null,
    eventId?: string | null,
    options?: StartRecordingOptions,
  ) => Promise<void>;
  /** Starts a quick microphone-only voice memo; `space` null uses `voice_memo_space`. */
  startVoiceMemo: (space?: string | null) => Promise<void>;
  stopRecording: () => Promise<void>;
  handleOutsideRecording: (payload: OutsideRecording) => Promise<void>;
  handleVaultMeetingUpdated: (payload: VaultMeetingUpdated) => Promise<void>;
  importAudio: (path: string) => Promise<void>;
  handleImportProgress: (progress: ImportProgress) => Promise<void>;
  retranscribe: (id: string, options: RetranscribeOptions) => Promise<void>;
  applyMovedMeeting: (meeting: Meeting) => void;
  /** The Audio Inbox made a meeting: listed, never opened. */
  addMeeting: (meeting: Meeting) => void;
  handleMeetingInsights: (payload: MeetingInsights) => Promise<void>;
  loadVaultStatus: () => Promise<void>;
  setVaultStatus: (status: VaultStatus) => void;

  loadKnownSpeakers: () => Promise<void>;
  assignSpeaker: (meetingId: string, label: string, target: SpeakerTarget) => Promise<boolean>;
  clearSpeaker: (meetingId: string, label: string) => Promise<boolean>;
  dismissSpeaker: (meetingId: string, label: string) => Promise<boolean>;
  renameSpeaker: (id: string, name: string) => Promise<boolean>;
  mergeSpeakers: (from: string, into: string) => Promise<boolean>;
  deleteSpeaker: (id: string) => Promise<boolean>;
  deleteVoiceprints: (id: string) => Promise<boolean>;
  clearSpeakerError: () => void;

  saveSettings: (settings: Settings) => Promise<boolean>;
  togglePrivacyMode: () => Promise<boolean>;
  setCopilotEnabled: (enabled: boolean) => Promise<boolean>;
  setEchoSuppression: (enabled: boolean) => Promise<void>;
  openMemoryCitation: (
    citation: MemoryCitation,
    options?: { allowAudio?: boolean },
  ) => Promise<void>;
  /** Switches to the meeting at the commitment's source, replaying near its timestamp when available. */
  openCommitmentSource: (
    meetingId: string,
    timestampMs: number | null,
    hasAudio: boolean,
  ) => Promise<void>;
  setSecret: (id: SecretId, value: string | null) => Promise<boolean>;
  openPrivacySettings: (pane: PrivacyPane) => Promise<void>;
  retryPermissions: () => Promise<void>;

  setActiveTab: (tab: NotesTab) => void;
  setActiveView: (view: ActiveView) => Promise<void>;
  setCommandPaletteOpen: (open: boolean) => void;
  toggleTranscript: () => void;
  toggleMemory: () => void;
  toggleCopilot: () => void;
  setActiveRail: (rail: RightRail) => void;
  setSettingsOpen: (open: boolean) => void;
  openSettings: (tab?: SettingsTab) => void;
  setSettingsTab: (tab: SettingsTab) => void;
  dismissPermissionDialog: () => void;
  setConfirmDialog: (dialog: ConfirmDialogState | null) => void;
  setSpacesDialogOpen: (open: boolean) => void;
  setMoveMeetingId: (id: string | null) => void;
  setRetranscribeMeetingId: (id: string | null) => void;
  dismissNoticeError: () => void;
  dismissInsightWarning: () => void;
  announce: (message: string) => void;
  resetForTests: () => void;
}

let saveChain: Promise<boolean> = Promise.resolve(true);
let openMeetingSeq = 0;
/** Goes up with every Reload or Keep mine, so only the last one chosen is carried out. */
let conflictChoiceSeq = 0;
/**
 * The `notesVersion` whose unsaved text the person agreed to leave behind. It covers that one
 * attempt: once leaving fails, or the person turns back to the notes, they count again.
 */
let givenUpVersion: number | null = null;
let insightsSeq = 0;
let knownSpeakersSeq = 0;
let outsideRawSeq = 0;
let outsideEnhancedSeq = 0;
let echoSeq = 0;
let vaultStatusSeq = 0;
/**
 * Imports started in this window. Only their failures are this window's to report: the Audio
 * Inbox reports its own, once, in its own line.
 */
const windowImports = new Set<string>();
/** Meetings being transcribed again: their `import-progress` events are handled here, not as imports. */
const retranscribingIds = new Set<string>();
/** Rust asks once per token, and waits only a moment for the one answer. */
const answeredQuitTokens = new Set<number>();

function normalizeOrigins(value: unknown): LineOrigin[] {
  return Array.isArray(value) ? (value as LineOrigin[]) : [];
}

const CONFLICT_GUARD_MESSAGE = "Choose Reload or Keep mine first.";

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

function recordingErrorState(error: unknown): Partial<AppStoreState> {
  if (isAppError(error) && error.kind === "microphone_denied") {
    return {
      isRecordingActionPending: false,
      permissionDialog: {
        missing: ["microphone"],
        message: error.message || "Microphone access is required to record your voice.",
      },
    };
  }
  if (isAppError(error) && error.kind === "system_audio_denied") {
    return {
      isRecordingActionPending: false,
      permissionDialog: {
        missing: ["system_audio"],
        message: error.message || "System audio access is required to capture other participants.",
      },
    };
  }
  return {
    isRecordingActionPending: false,
    noticeError: formatAppError(error, "Could not start recording").message,
  };
}

/** The recording runs whatever happens here; only the call may not open. */
async function joinCall(
  eventId: string,
  set: (partial: Partial<AppStoreState>) => void,
): Promise<void> {
  try {
    await api.joinMeeting(eventId);
  } catch (error) {
    set({ noticeError: formatAppError(error, "Could not open the call").message });
  }
}

/** Shows a meeting whose recording has just started, here or outside the window. */
function openStartedMeeting(
  started: Meeting,
  eventId: string | null,
  set: (partial: Partial<AppStoreState> | ((s: AppStoreState) => Partial<AppStoreState>)) => void,
  get: () => AppStoreState,
): void {
  // A meeting still being read must not take the place of this one.
  openMeetingSeq += 1;
  useAgendaStore.getState().closeBrief();
  if (eventId) useAgendaStore.getState().dismissReadyBrief(eventId);
  void useMemoryStore.getState().loadMeetingCommitments(started.id);
  useRecordingStore.getState().applyRecordingState({ meeting_id: started.id, elapsed_ms: 0 });
  useTranscriptStore.getState().clearSttStatus();
  useTranscriptStore.getState().setMeetingTranscript(started.id, []);
  useSpacesStore.getState().reveal(started.space);
  set((state) => ({
    isRecordingActionPending: false,
    loadingMeetingDetail: false,
    meetings: upsertMeeting(state.meetings, started),
    activeMeetingId: started.id,
    activeMeeting: started,
    rawNotes: "",
    savedRawNotes: "",
    externalConflict: false,
    enhancedNotes: null,
    enhancedOrigins: [],
    anchors: [],
    speakers: [],
    attendees: [],
    isDirty: false,
    saveStatus: "idle",
    saveError: null,
    speakerError: null,
    activeTab: "notes",
    activeView: "meeting",
    permissionDialog: null,
    liveAnnouncement: "Recording started",
  }));

  // Populate calendar attendees without touching any notes the user starts typing.
  const { notesVersion, notesReloads } = get();
  void api
    .getMeeting(started.id)
    .then((detail) => {
      if (get().activeMeetingId !== started.id) return;
      // The file may have been written in another app before the meeting was opened here.
      const untouched =
        get().savedRawNotes === "" &&
        get().notesVersion === notesVersion &&
        get().notesReloads === notesReloads;
      set({
        attendees: Array.isArray(detail.attendees) ? detail.attendees : [],
        speakers: Array.isArray(detail.speakers) ? detail.speakers : [],
        ...(untouched && detail.raw_notes
          ? {
              rawNotes: detail.raw_notes,
              savedRawNotes: detail.raw_notes,
              anchors: toAnchorDrafts(detail.anchors),
              notesReloads: notesReloads + 1,
            }
          : {}),
      });
    })
    .catch(() => {
      // Non-fatal: recording is already running.
    });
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
  savedRawNotes: "",
  externalConflict: false,
  enhancedNotes: null,
  enhancedOrigins: [],
  anchors: [],
  speakers: [],
  attendees: [],
  knownSpeakers: [],
  notesVersion: 0,
  notesReloads: 0,
  isDirty: false,
  saveStatus: "idle",
  saveError: null,

  importProgress: {},
  activeTab: "notes",
  activeRail: "transcript",
  activeView: "meeting",
  commandPaletteOpen: false,
  settingsOpen: false,
  settingsTab: "general",
  permissionDialog: null,
  confirmDialog: null,
  spacesDialogOpen: false,
  moveMeetingId: null,
  retranscribeMeetingId: null,
  retranscribingMeetingId: null,
  vaultStatus: null,
  isEnhancing: false,
  isRecordingActionPending: false,
  noticeError: null,
  insightWarning: null,
  speakerError: null,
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

    // Load secondary Phase 2 data without blocking startup or vault setup.
    void get().loadVaultStatus();
    void useSpacesStore.getState().load();
    void useInboxStore.getState().load();
    void useModelStore.getState().loadModels();
    void useMemoryStore.getState().loadStatus();
    void useMemoryStore.getState().loadOpenCommitments();
    void useAgendaStore.getState().refreshCalendar();
    void useDetectStore.getState().loadDetection();
    void get().loadKnownSpeakers();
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
    useAgendaStore.getState().closeBrief();
    const leaveAnyway = () => void get().selectMeeting(id, seekMs);
    const isOpen = () => get().activeMeetingId === id && get().activeMeeting !== null;
    if (!isOpen() && !(await get().leaveNotes(leaveAnyway))) return;

    // Asked again after saving: a recording started outside may have opened this meeting meanwhile.
    if (isOpen()) {
      givenUpVersion = null;
      if (get().loadingMeetingDetail) {
        // Back to the open meeting, so one still being read must not take its place.
        openMeetingSeq += 1;
        set({ loadingMeetingDetail: false });
      }
      set({ activeView: "meeting" });
      if (seekMs !== null) {
        usePlayerStore.getState().playFrom(id, seekMs, null);
      }
      return;
    }

    const seq = ++openMeetingSeq;
    set({ loadingMeetingDetail: true, noticeError: null });
    // A save of text that was given up can still be on its way, maybe to this very meeting.
    await saveChain;
    if (seq !== openMeetingSeq) return;

    try {
      const detail = await api.getMeeting(id);
      if (seq !== openMeetingSeq) return;
      // Until here the meeting before is still open, and its notes can be typed in.
      const left = await get().leaveNotes(leaveAnyway);
      if (seq !== openMeetingSeq) return;
      if (!left) {
        set({ loadingMeetingDetail: false });
        return;
      }

      useTranscriptStore.getState().setMeetingTranscript(detail.meeting.id, detail.segments);
      void useMemoryStore.getState().loadMeetingCommitments(detail.meeting.id);
      // Opened from a search, a citation or a brief: the list must show where it is.
      useSpacesStore.getState().reveal(detail.meeting.space);
      set((state) => ({
        meetings: upsertMeeting(state.meetings, detail.meeting),
        activeMeetingId: detail.meeting.id,
        activeMeeting: detail.meeting,
        rawNotes: detail.raw_notes,
        savedRawNotes: detail.raw_notes,
        externalConflict: false,
        enhancedNotes: detail.enhanced_notes,
        enhancedOrigins: normalizeOrigins(detail.enhanced_origins),
        anchors: toAnchorDrafts(detail.anchors),
        speakers: Array.isArray(detail.speakers) ? detail.speakers : [],
        attendees: Array.isArray(detail.attendees) ? detail.attendees : [],
        isDirty: false,
        saveStatus: "idle",
        saveError: null,
        speakerError: null,
        activeTab: "notes",
        activeView: "meeting",
        loadingMeetingDetail: false,
      }));

      if (seekMs !== null) {
        usePlayerStore.getState().playFrom(detail.meeting.id, seekMs, null);
      }
    } catch (error) {
      if (seq !== openMeetingSeq) return;
      givenUpVersion = null;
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
          savedRawNotes: deletedActive ? "" : state.savedRawNotes,
          externalConflict: deletedActive ? false : state.externalConflict,
          enhancedNotes: deletedActive ? null : state.enhancedNotes,
          enhancedOrigins: deletedActive ? [] : state.enhancedOrigins,
          anchors: deletedActive ? [] : state.anchors,
          speakers: deletedActive ? [] : state.speakers,
          attendees: deletedActive ? [] : state.attendees,
          isDirty: deletedActive ? false : state.isDirty,
          saveStatus: deletedActive ? "idle" : state.saveStatus,
          liveAnnouncement: "Meeting deleted",
        };
      });
      void useMemoryStore.getState().loadOpenCommitments();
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
    if (state.externalConflict) {
      return Promise.resolve(false);
    }
    if (!state.activeMeetingId || !state.isDirty) {
      return saveChain;
    }

    const meetingId = state.activeMeetingId;
    const rawNotes = state.rawNotes;
    const anchors = state.anchors;
    const version = state.notesVersion;

    set({ saveStatus: "saving", saveError: null });

    const run = async (): Promise<boolean> => {
      const before = get();
      if (before.activeMeetingId !== meetingId || before.externalConflict) {
        return false;
      }
      const baseRawNotes = before.savedRawNotes;

      try {
        await api.saveRawNotes(meetingId, rawNotes, anchors, baseRawNotes);
        set((latest) => {
          if (latest.activeMeetingId !== meetingId) {
            return {};
          }
          const stillLatest = latest.notesVersion === version;
          return {
            // Advance to the text that was sent, never what may have been typed since.
            savedRawNotes: rawNotes,
            isDirty: stillLatest ? false : latest.isDirty,
            // The file may have been changed again since, which the banner says.
            saveStatus: latest.externalConflict ? "idle" : stillLatest ? "saved" : latest.saveStatus,
            saveError: null,
          };
        });
        return true;
      } catch (error) {
        const message = formatAppError(error, "Could not save notes").message;
        const isConflict = isAppError(error) && error.kind === "conflict";
        set((latest) =>
          latest.activeMeetingId === meetingId
            ? {
                saveStatus: "error",
                saveError: message,
                externalConflict: isConflict ? true : latest.externalConflict,
                liveAnnouncement: isConflict ? message : latest.liveAnnouncement,
              }
            : {},
        );
        return false;
      }
    };

    const next = saveChain.then(run, run);
    saveChain = next;
    return next;
  },

  /**
   * Saves before something else takes the editor's place. False while text is still unsaved: then
   * the person decides, and `leaveAnyway` runs if they give that text up.
   */
  leaveNotes: async (leaveAnyway) => {
    const isGivenUp = () => get().isDirty && get().notesVersion === givenUpVersion;
    // Typing goes on while a save runs, so save until nothing is left.
    while (get().activeMeetingId && get().isDirty && !get().externalConflict && !isGivenUp()) {
      const meetingId = get().activeMeetingId;
      // A refused save says nothing about a meeting that was opened while it waited.
      if (!(await get().flushRawNotes()) && get().activeMeetingId === meetingId) break;
    }
    const { activeMeetingId, externalConflict, isDirty, notesVersion, saveError } = get();
    if (isGivenUp()) return true;
    if (activeMeetingId && externalConflict) {
      set({ noticeError: CONFLICT_GUARD_MESSAGE });
      return false;
    }
    if (activeMeetingId && isDirty) {
      set({
        confirmDialog: {
          title: "Leave without saving?",
          body: `Your latest notes could not be saved. Leaving drops what you typed since the last save. ${saveError ?? ""}`.trim(),
          confirmLabel: "Leave without saving",
          destructive: true,
          onConfirm: async () => {
            // Still marked unsaved: if leaving fails, the text is on screen and not in the file.
            givenUpVersion = notesVersion;
            leaveAnyway();
          },
        },
      });
      return false;
    }
    return true;
  },

  reloadActiveMeetingFromDisk: async () => {
    const meetingId = get().activeMeetingId;
    if (!meetingId) return;
    const seq = ++openMeetingSeq;
    const choice = ++conflictChoiceSeq;
    const version = get().notesVersion;
    const isCurrent = () =>
      seq === openMeetingSeq &&
      choice === conflictChoiceSeq &&
      get().activeMeetingId === meetingId;
    set({ loadingMeetingDetail: false, saveStatus: "idle" });
    // A save already on its way must land before the read, not after it.
    await saveChain;
    if (!isCurrent()) return;
    const rawSeq = outsideRawSeq;
    try {
      const detail = await api.getMeeting(meetingId);
      if (!isCurrent()) return;
      if (useRecordingStore.getState().meetingId !== meetingId) {
        useTranscriptStore.getState().setMeetingTranscript(detail.meeting.id, detail.segments);
      }
      set((state) => ({
        meetings: upsertMeeting(state.meetings, detail.meeting),
        activeMeeting: detail.meeting,
        enhancedNotes: detail.enhanced_notes,
        enhancedOrigins: normalizeOrigins(detail.enhanced_origins),
        speakers: Array.isArray(detail.speakers) ? detail.speakers : [],
        attendees: Array.isArray(detail.attendees) ? detail.attendees : [],
        // Typed on since the click: that text stays, and so does the banner with its choice.
        ...(state.notesVersion === version
          ? {
              rawNotes: detail.raw_notes,
              savedRawNotes: detail.raw_notes,
              anchors: toAnchorDrafts(detail.anchors),
              notesVersion: state.notesVersion + 1,
              notesReloads: state.notesReloads + 1,
              isDirty: false,
              // Changed outside once more during the read, which may have missed it.
              externalConflict: rawSeq !== outsideRawSeq,
              saveStatus: "idle" as const,
              saveError: null,
              noticeError: null,
              liveAnnouncement: "Reloaded notes from disk",
            }
          : {}),
      }));
    } catch (error) {
      if (!isCurrent()) return;
      set({ noticeError: formatAppError(error, "Could not reload notes").message });
    }
  },

  keepMyRawNotes: () => {
    const state = get();
    if (!state.activeMeetingId) {
      return Promise.resolve(false);
    }

    const meetingId = state.activeMeetingId;
    const rawNotes = state.rawNotes;
    const anchors = state.anchors;
    const version = state.notesVersion;
    const choice = ++conflictChoiceSeq;
    givenUpVersion = null;

    set({ saveStatus: "saving", saveError: null, noticeError: null });

    const run = async (): Promise<boolean> => {
      // The last choice counts: this one may have waited for a save while Reload was chosen.
      if (choice !== conflictChoiceSeq || get().activeMeetingId !== meetingId) {
        return false;
      }
      try {
        await api.saveRawNotes(meetingId, rawNotes, anchors, null);
        set((latest) => {
          if (latest.activeMeetingId !== meetingId) {
            return {};
          }
          const stillLatest = latest.notesVersion === version;
          return {
            savedRawNotes: rawNotes,
            // Reload was chosen while this was being written, and is still to come.
            externalConflict: choice !== conflictChoiceSeq,
            isDirty: stillLatest ? false : latest.isDirty,
            saveStatus: stillLatest ? "saved" : latest.saveStatus,
            saveError: null,
            liveAnnouncement: "Kept your notes",
          };
        });
        return true;
      } catch (error) {
        const message = formatAppError(error, "Could not save notes").message;
        set((latest) =>
          latest.activeMeetingId === meetingId
            ? { saveStatus: "error", saveError: message, noticeError: message }
            : {},
        );
        return false;
      }
    };

    const next = saveChain.then(run, run);
    saveChain = next;
    return next;
  },

  flushBeforeQuit: async (token) => {
    if (answeredQuitTokens.has(token)) return;
    answeredQuitTokens.add(token);
    // Rust gives quit flushing 1.5 s; stop waiting slightly earlier so a backup copy can still run.
    let timeoutId: ReturnType<typeof setTimeout> | undefined;
    const deadline = new Promise<"timeout">((resolve) => {
      timeoutId = setTimeout(() => resolve("timeout"), 1_100);
    });
    try {
      const saveLoop = (async () => {
        // Typing goes on while a save runs. No dialog may open here: nobody is left to answer it.
        while (get().activeMeetingId && get().isDirty && !get().externalConflict) {
          const meetingId = get().activeMeetingId;
          if (!(await get().flushRawNotes()) && get().activeMeetingId === meetingId) break;
        }
        return "done" as const;
      })();
      await Promise.race([saveLoop, deadline]);
      const { activeMeetingId, isDirty, rawNotes } = get();
      // Refused, timed out, or behind the banner: a new file beside the meeting's overwrites nothing.
      if (activeMeetingId && isDirty) await api.saveNotesCopy(activeMeetingId, rawNotes);
    } catch {
      // A failed copy has nobody left to tell, and quitting goes on.
    } finally {
      if (timeoutId !== undefined) clearTimeout(timeoutId);
      try {
        await api.quitFlushed(token);
      } catch {
        // Rust stops waiting by itself.
      }
    }
  },

  enhanceNotes: async (id, allowCloud = false) => {
    if (get().isEnhancing) return;
    if (get().externalConflict && get().activeMeetingId === id) {
      set({ noticeError: CONFLICT_GUARD_MESSAGE });
      return;
    }
    if (get().activeMeetingId === id && get().isDirty) {
      const saved = await get().flushRawNotes();
      if (!saved) return;
    }

    set({ isEnhancing: true, noticeError: null, liveAnnouncement: "Enhancing notes" });
    try {
      const detail = await api.enhanceNotes(id, allowCloud);
      // Never overwrite raw notes or anchors from the enhance response.
      set((state) => ({
        isEnhancing: false,
        meetings: upsertMeeting(state.meetings, detail.meeting),
        activeMeeting: state.activeMeetingId === id ? detail.meeting : state.activeMeeting,
        enhancedNotes: state.activeMeetingId === id ? detail.enhanced_notes : state.enhancedNotes,
        enhancedOrigins:
          state.activeMeetingId === id
            ? normalizeOrigins(detail.enhanced_origins)
            : state.enhancedOrigins,
        activeTab: state.activeMeetingId === id ? "enhanced" : state.activeTab,
        liveAnnouncement: "Enhanced notes ready",
      }));
    } catch (error) {
      if (isAppError(error) && error.kind === "cloud_blocked" && !allowCloud) {
        const settings = get().settings;
        set({
          isEnhancing: false,
          liveAnnouncement: "Cloud request blocked by Local-Only mode",
          confirmDialog: {
            title: "Send this meeting once?",
            body: buildCloudBlockedBody("this meeting's transcript and your notes", settings),
            confirmLabel: "Send once",
            destructive: false,
            // Not awaited: the dialog closes and the button shows "Enhancing…" as usual.
            onConfirm: async () => {
              void get().enhanceNotes(id, true);
            },
          },
        });
        return;
      }
      set({
        isEnhancing: false,
        noticeError: formatAppError(error, "Could not enhance notes").message,
        liveAnnouncement: "Could not enhance notes",
      });
    }
  },

  startRecording: async (title = null, eventId = null, options = {}) => {
    if (get().isRecordingActionPending) return;
    // Taken once, so that "Leave without saving?" starts it where it was asked for.
    const space = options.space !== undefined ? options.space : useSpacesStore.getState().filter;
    const again = { ...options, space };
    set({ isRecordingActionPending: true, noticeError: null });

    try {
      if (!(await get().leaveNotes(() => void get().startRecording(title, eventId, again)))) {
        set({ isRecordingActionPending: false });
        return;
      }
      const meeting = await api.startRecording(title, eventId, space);
      // Only once the recording runs: a call that opens first would hide our own errors.
      if (options.join && eventId) void joinCall(eventId, set);
      const open = () => openStartedMeeting(meeting, eventId, set, get);
      // Starting takes a moment, and the open notes can be typed in until it is done.
      if (await get().leaveNotes(open)) {
        open();
      } else {
        set((state) => ({
          isRecordingActionPending: false,
          meetings: upsertMeeting(state.meetings, meeting),
        }));
      }
    } catch (error) {
      givenUpVersion = null;
      set(recordingErrorState(error));
    }
  },

  startVoiceMemo: async (space = null) => {
    if (get().isRecordingActionPending) return;
    const targetSpace = space ?? null;
    set({ isRecordingActionPending: true, noticeError: null });

    try {
      if (!(await get().leaveNotes(() => void get().startVoiceMemo(targetSpace)))) {
        set({ isRecordingActionPending: false });
        return;
      }
      const started = await api.startVoiceMemo(targetSpace);
      const open = () => openStartedMeeting(started, null, set, get);
      // Like a recording, the memo starts before the open notes are left behind.
      if (await get().leaveNotes(open)) {
        open();
      } else {
        set((state) => ({
          isRecordingActionPending: false,
          meetings: upsertMeeting(state.meetings, started),
        }));
      }
    } catch (error) {
      givenUpVersion = null;
      set(recordingErrorState(error));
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
      useCopilotStore.getState().clearSuggestions();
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

  handleOutsideRecording: async (payload) => {
    if (payload.error) {
      set(recordingErrorState(payload.error));
      return;
    }

    if (payload.recording && payload.meeting) {
      const started = payload.meeting;
      set((state) => ({ meetings: upsertMeeting(state.meetings, started) }));
      // Opened already, for example by `bootstrap`: opening it again would empty its notes.
      if (get().activeMeetingId === started.id) return;
      const open = () => {
        if (get().activeMeetingId !== started.id) openStartedMeeting(started, null, set, get);
      };
      if (await get().leaveNotes(open)) open();
      return;
    }

    // Stopped outside the window.
    useCopilotStore.getState().clearSuggestions();
    if (payload.meeting) {
      const stopped = payload.meeting;
      set((state) => ({
        meetings: upsertMeeting(state.meetings, stopped),
        activeMeeting: state.activeMeetingId === stopped.id ? stopped : state.activeMeeting,
        liveAnnouncement: "Recording stopped",
      }));
    } else {
      set({ liveAnnouncement: "Recording stopped" });
    }
    await get().refreshMeetings();
    const openId = get().activeMeetingId;
    if (openId && (!payload.meeting || payload.meeting.id === openId)) {
      const openSeq = openMeetingSeq;
      try {
        const detail = await api.getMeeting(openId);
        if (openSeq !== openMeetingSeq || get().activeMeetingId !== openId) return;
        set((state) => ({
          meetings: upsertMeeting(state.meetings, detail.meeting),
          activeMeeting: detail.meeting,
          speakers: Array.isArray(detail.speakers) ? detail.speakers : [],
          attendees: Array.isArray(detail.attendees) ? detail.attendees : [],
        }));
      } catch {
        // Keep existing view if refresh fails.
      }
    }
  },

  handleVaultMeetingUpdated: async (payload) => {
    set((state) => ({
      meetings: upsertMeeting(state.meetings, payload.meeting),
    }));

    if (get().activeMeetingId !== payload.meeting_id) {
      return;
    }

    if (payload.change === "missing") {
      set({
        noticeError: "This meeting's file was moved or deleted outside the app.",
      });
      return;
    }

    if (payload.title_changed) {
      set((state) =>
        state.activeMeetingId === payload.meeting_id
          ? { activeMeeting: payload.meeting }
          : {},
      );
    }

    const rawDirty = payload.raw_changed && get().isDirty;
    if (rawDirty) {
      set({
        externalConflict: true,
        saveStatus: "idle",
        liveAnnouncement: "This meeting's notes were changed in another app.",
      });
    }

    // Counted apart: a later change to one part must not drop the read of the other.
    const rawSeq = payload.raw_changed ? ++outsideRawSeq : null;
    const enhancedSeq = payload.enhanced_changed ? ++outsideEnhancedSeq : null;
    if (enhancedSeq === null && (rawSeq === null || rawDirty)) {
      return;
    }

    const openSeq = openMeetingSeq;
    try {
      const detail = await api.getMeeting(payload.meeting_id);
      if (openSeq !== openMeetingSeq || get().activeMeetingId !== payload.meeting_id) {
        return;
      }

      set((latest) => {
        if (latest.activeMeetingId !== payload.meeting_id) {
          return {};
        }
        const next: Partial<AppStoreState> = {
          meetings: upsertMeeting(latest.meetings, detail.meeting),
        };
        if (payload.title_changed) {
          next.activeMeeting = detail.meeting;
        }
        if (enhancedSeq === outsideEnhancedSeq) {
          next.enhancedNotes = detail.enhanced_notes;
          next.enhancedOrigins = normalizeOrigins(detail.enhanced_origins);
        }
        if (rawSeq === outsideRawSeq && !rawDirty) {
          // Re-check dirtiness after the async read so edits typed in the meantime survive.
          if (latest.isDirty || latest.externalConflict) {
            next.externalConflict = true;
            next.saveStatus = "idle";
            next.liveAnnouncement = "This meeting's notes were changed in another app.";
          } else {
            next.rawNotes = detail.raw_notes;
            next.savedRawNotes = detail.raw_notes;
            next.anchors = toAnchorDrafts(detail.anchors);
            next.notesReloads = latest.notesReloads + 1;
            next.saveStatus = "idle";
            next.saveError = null;
          }
        }
        return next;
      });
    } catch {
      // Keep the existing view if the re-read fails.
    }
  },

  importAudio: async (path) => {
    set({ noticeError: null });
    try {
      const meeting = await api.importAudio(path, useSpacesStore.getState().filter);
      const already = get().importProgress[meeting.id];
      if (!already || (already.stage !== "done" && already.stage !== "failed")) {
        windowImports.add(meeting.id);
      }
      set((state) => {
        const existing = state.importProgress[meeting.id];
        // A fast import-progress event can land before invoke() resolves; keep it and report failure once.
        if (existing) {
          return {
            meetings: upsertMeeting(state.meetings, meeting),
            ...(existing.stage === "failed"
              ? {
                  noticeError:
                    existing.message ||
                    "Audio import failed. Check the file format and try again.",
                  liveAnnouncement: "Audio import failed",
                }
              : existing.stage === "done"
                ? { liveAnnouncement: "Audio import finished" }
                : { liveAnnouncement: `Importing ${meeting.title}` }),
          };
        }
        return {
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
        };
      });
    } catch (error) {
      set({ noticeError: formatAppError(error, "Could not import audio").message });
    }
  },

  handleImportProgress: async (progress) => {
    if (retranscribingIds.has(progress.meeting_id)) {
      return;
    }

    set((state) => ({
      importProgress: {
        ...state.importProgress,
        [progress.meeting_id]: progress,
      },
    }));

    const fromWindow = windowImports.has(progress.meeting_id);
    if (progress.stage === "done" || progress.stage === "failed") {
      windowImports.delete(progress.meeting_id);
    }
    if (progress.stage === "done") {
      if (fromWindow) set({ liveAnnouncement: "Audio import finished" });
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
              enhancedOrigins: normalizeOrigins(detail.enhanced_origins),
            }));
          }
        } catch {
          // Keep current state; refreshMeetings already reported any storage error.
        }
      }
    } else if (progress.stage === "failed" && fromWindow) {
      set({
        noticeError: progress.message || "Audio import failed. Check the file format and try again.",
        liveAnnouncement: "Audio import failed",
      });
    }
  },

  retranscribe: async (id, options) => {
    if (get().retranscribingMeetingId !== null) return;
    retranscribingIds.add(id);
    set({
      retranscribingMeetingId: id,
      noticeError: null,
      liveAnnouncement: "Transcribing again",
    });
    try {
      const detail = await api.retranscribeMeeting(id, options);
      // Never touch rawNotes, savedRawNotes, anchors, notesVersion, notesReloads, or save state.
      set((state) => {
        const nextProgress = { ...state.importProgress };
        delete nextProgress[id];
        const isOpen = state.activeMeetingId === id;
        if (isOpen) {
          useTranscriptStore.getState().setMeetingTranscript(detail.meeting.id, detail.segments);
        }
        return {
          retranscribingMeetingId: null,
          meetings: upsertMeeting(state.meetings, detail.meeting),
          importProgress: nextProgress,
          ...(isOpen
            ? {
                activeMeeting: detail.meeting,
                speakers: Array.isArray(detail.speakers) ? detail.speakers : [],
                attendees: Array.isArray(detail.attendees) ? detail.attendees : [],
              }
            : {}),
          liveAnnouncement: "Transcript updated",
        };
      });
    } catch (error) {
      set((state) => {
        const nextProgress = { ...state.importProgress };
        delete nextProgress[id];
        return {
          retranscribingMeetingId: null,
          importProgress: nextProgress,
          noticeError: formatAppError(error, "Could not transcribe again").message,
          liveAnnouncement: "Could not transcribe again",
        };
      });
    } finally {
      retranscribingIds.delete(id);
    }
  },

  loadVaultStatus: async () => {
    const seq = ++vaultStatusSeq;
    try {
      const status = await api.vaultStatus();
      if (seq === vaultStatusSeq && status) {
        set({ vaultStatus: status });
      }
    } catch {
      // Leave current status unchanged if unavailable.
    }
  },

  setVaultStatus: (vaultStatus) => {
    vaultStatusSeq += 1;
    set({ vaultStatus });
  },

  applyMovedMeeting: (meeting) => {
    set((state) => ({
      meetings: upsertMeeting(state.meetings, meeting),
      activeMeeting: state.activeMeetingId === meeting.id ? meeting : state.activeMeeting,
    }));
  },

  addMeeting: (meeting) => {
    set((state) => ({ meetings: upsertMeeting(state.meetings, meeting) }));
  },

  handleMeetingInsights: async (payload) => {
    if (payload.warning) {
      set({ insightWarning: payload.warning, liveAnnouncement: payload.warning });
    }

    if (get().activeMeetingId !== payload.meeting_id) {
      void useMemoryStore.getState().loadOpenCommitments();
      return;
    }

    const seq = ++insightsSeq;
    try {
      const detail = await api.getMeeting(payload.meeting_id);
      if (seq !== insightsSeq || get().activeMeetingId !== payload.meeting_id) {
        return;
      }
      // Never touch rawNotes, anchors, notesVersion, isDirty, or saveStatus.
      // While recording, the live transcript is ahead of what was just read.
      if (useRecordingStore.getState().meetingId !== payload.meeting_id) {
        useTranscriptStore.getState().setMeetingTranscript(detail.meeting.id, detail.segments);
      }
      set((state) => ({
        meetings: upsertMeeting(state.meetings, detail.meeting),
        activeMeeting: detail.meeting,
        speakers: Array.isArray(detail.speakers) ? detail.speakers : [],
        attendees: Array.isArray(detail.attendees) ? detail.attendees : [],
      }));
      void useMemoryStore.getState().loadMeetingCommitments(payload.meeting_id);
      void useMemoryStore.getState().loadOpenCommitments();
    } catch {
      // Keep the existing view if the reload fails.
    }
  },

  loadKnownSpeakers: async () => {
    const seq = ++knownSpeakersSeq;
    try {
      const list = await api.listSpeakers();
      if (seq !== knownSpeakersSeq) return;
      set({ knownSpeakers: Array.isArray(list) ? list : [] });
    } catch {
      // Leave current speaker list unchanged.
    }
  },

  assignSpeaker: async (meetingId, label, target) => {
    set({ speakerError: null });
    try {
      const speakers = await api.assignSpeaker(meetingId, label, target);
      if (get().activeMeetingId === meetingId) {
        set({ speakers: Array.isArray(speakers) ? speakers : [] });
      }
      void get().loadKnownSpeakers();
      set({ liveAnnouncement: "Speaker updated" });
      return true;
    } catch (error) {
      set({ speakerError: formatAppError(error, "Could not name speaker").message });
      return false;
    }
  },

  clearSpeaker: async (meetingId, label) => {
    set({ speakerError: null });
    try {
      const speakers = await api.clearSpeaker(meetingId, label);
      if (get().activeMeetingId === meetingId) {
        set({ speakers: Array.isArray(speakers) ? speakers : [] });
      }
      void get().loadKnownSpeakers();
      set({ liveAnnouncement: "Speaker match undone" });
      return true;
    } catch (error) {
      set({ speakerError: formatAppError(error, "Could not undo speaker match").message });
      return false;
    }
  },

  dismissSpeaker: async (meetingId, label) => {
    set({ speakerError: null });
    try {
      const speakers = await api.dismissSpeaker(meetingId, label);
      if (get().activeMeetingId === meetingId) {
        set({ speakers: Array.isArray(speakers) ? speakers : [] });
      }
      set({ liveAnnouncement: "Suggestion dismissed" });
      return true;
    } catch (error) {
      set({ speakerError: formatAppError(error, "Could not dismiss suggestion").message });
      return false;
    }
  },

  renameSpeaker: async (id, name) => {
    const trimmed = name.trim();
    if (!trimmed) return false;
    set({ speakerError: null });
    try {
      const list = await api.renameSpeaker(id, trimmed);
      set({ knownSpeakers: Array.isArray(list) ? list : [], liveAnnouncement: "Person renamed" });
      const activeId = get().activeMeetingId;
      if (activeId) {
        void get().handleMeetingInsights({ meeting_id: activeId, warning: null });
      }
      return true;
    } catch (error) {
      set({ speakerError: formatAppError(error, "Could not rename person").message });
      return false;
    }
  },

  mergeSpeakers: async (from, into) => {
    set({ speakerError: null });
    try {
      const list = await api.mergeSpeakers(from, into);
      set({ knownSpeakers: Array.isArray(list) ? list : [], liveAnnouncement: "People merged" });
      const activeId = get().activeMeetingId;
      if (activeId) {
        void get().handleMeetingInsights({ meeting_id: activeId, warning: null });
      }
      return true;
    } catch (error) {
      set({ speakerError: formatAppError(error, "Could not merge people").message });
      return false;
    }
  },

  deleteSpeaker: async (id) => {
    set({ speakerError: null });
    try {
      const list = await api.deleteSpeaker(id);
      set({ knownSpeakers: Array.isArray(list) ? list : [], liveAnnouncement: "Person deleted" });
      const activeId = get().activeMeetingId;
      if (activeId) {
        void get().handleMeetingInsights({ meeting_id: activeId, warning: null });
      }
      return true;
    } catch (error) {
      set({ speakerError: formatAppError(error, "Could not delete person").message });
      return false;
    }
  },

  deleteVoiceprints: async (id) => {
    set({ speakerError: null });
    try {
      const list = await api.deleteVoiceprints(id);
      set({
        knownSpeakers: Array.isArray(list) ? list : [],
        liveAnnouncement: "Voiceprint deleted",
      });
      return true;
    } catch (error) {
      set({ speakerError: formatAppError(error, "Could not delete voiceprint").message });
      return false;
    }
  },

  clearSpeakerError: () => set({ speakerError: null }),

  saveSettings: async (settings) => {
    set({ noticeError: null });
    try {
      const saved = await api.saveSettings(settings);
      set({ settings: saved, liveAnnouncement: "Settings saved" });
      await get().refreshMeetings();
      void useMemoryStore.getState().loadStatus();
      return true;
    } catch (error) {
      set({ noticeError: formatAppError(error, "Could not save settings").message });
      return false;
    }
  },

  togglePrivacyMode: async () => {
    if (useRecordingStore.getState().meetingId !== null) {
      return false;
    }
    const current = get().settings;
    if (!current) return false;
    const nextMode = current.privacy_mode === "local_only" ? "cloud_fast" : "local_only";
    return get().saveSettings({
      ...current,
      privacy_mode: nextMode,
    });
  },

  setCopilotEnabled: async (enabled) => {
    const current = get().settings;
    if (!current) return false;
    return get().saveSettings({
      ...current,
      copilot_enabled: enabled,
    });
  },

  setEchoSuppression: async (enabled) => {
    const before = get().settings;
    if (!before) return;
    const seq = ++echoSeq;
    // The switch moves at once; the gate in Rust follows mid-recording.
    set({ settings: { ...before, echo_suppression: enabled } });
    try {
      const saved = await api.setEchoSuppression(enabled);
      if (seq === echoSeq) set({ settings: saved });
    } catch (error) {
      if (seq !== echoSeq) return;
      set((state) => ({
        settings: state.settings
          ? { ...state.settings, echo_suppression: before.echo_suppression }
          : state.settings,
        noticeError: formatAppError(error, "Could not change speaker-bleed suppression").message,
      }));
    }
  },

  openMemoryCitation: async (citation, options = {}) => {
    const allowAudio = options.allowAudio ?? true;
    await get().selectMeeting(citation.meeting_id, null);
    const { activeMeeting } = get();
    // It may have been deleted since, or unsaved notes kept the other meeting open.
    if (activeMeeting?.id !== citation.meeting_id) return;
    // A passage from the notes has no time to go to.
    if (citation.start_ms === null) return;

    // Checked now, because the recording may have expired since the answer.
    if (allowAudio && citation.has_audio && activeMeeting.audio_path !== null) {
      // `playFrom` starts 2 s early by itself.
      usePlayerStore.getState().playFrom(citation.meeting_id, citation.start_ms, null);
      return;
    }
    useTranscriptStore
      .getState()
      .requestScrollTo(
        citation.start_ms,
        allowAudio ? "The recording for this meeting is no longer kept." : null,
      );
    get().setActiveRail("transcript");
  },

  openCommitmentSource: async (meetingId, timestampMs, hasAudio) => {
    set({ activeView: "meeting" });
    const seekMs =
      hasAudio && timestampMs !== null ? Math.max(0, timestampMs - REPLAY_LEAD_IN_MS) : null;
    await get().selectMeeting(meetingId, seekMs);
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
  setActiveView: async (view) => {
    if (view === "commitments_hub") {
      // Flush what can be saved, but keep the open meeting (and any unsaved text) intact.
      if (get().activeMeetingId && get().isDirty && !get().externalConflict) {
        while (get().activeMeetingId && get().isDirty && !get().externalConflict) {
          const meetingId = get().activeMeetingId;
          if (!(await get().flushRawNotes()) && get().activeMeetingId === meetingId) break;
        }
      }
      set({ activeView: "commitments_hub" });
      return;
    }
    set({ activeView: "meeting" });
  },
  setCommandPaletteOpen: (commandPaletteOpen) => set({ commandPaletteOpen }),
  toggleTranscript: () =>
    set((state) => ({
      activeRail: state.activeRail === "transcript" ? null : "transcript",
    })),
  toggleMemory: () =>
    set((state) => ({
      activeRail: state.activeRail === "memory" ? null : "memory",
    })),
  toggleCopilot: () =>
    set((state) => ({
      activeRail: state.activeRail === "copilot" ? null : "copilot",
    })),
  setActiveRail: (activeRail) => set({ activeRail }),
  setSettingsOpen: (settingsOpen) => set({ settingsOpen }),
  openSettings: (tab = "general") => set({ settingsOpen: true, settingsTab: tab }),
  setSettingsTab: (settingsTab) => set({ settingsTab }),
  dismissPermissionDialog: () => set({ permissionDialog: null }),
  setConfirmDialog: (confirmDialog) => set({ confirmDialog }),
  setSpacesDialogOpen: (spacesDialogOpen) => set({ spacesDialogOpen }),
  setMoveMeetingId: (moveMeetingId) => set({ moveMeetingId }),
  setRetranscribeMeetingId: (retranscribeMeetingId) => set({ retranscribeMeetingId }),
  dismissNoticeError: () => set({ noticeError: null }),
  dismissInsightWarning: () => set({ insightWarning: null }),
  announce: (liveAnnouncement) => set({ liveAnnouncement }),

  resetForTests: () => {
    saveChain = Promise.resolve(true);
    openMeetingSeq = 0;
    conflictChoiceSeq = 0;
    givenUpVersion = null;
    insightsSeq = 0;
    knownSpeakersSeq = 0;
    outsideRawSeq = 0;
    outsideEnhancedSeq = 0;
    echoSeq = 0;
    vaultStatusSeq = 0;
    windowImports.clear();
    retranscribingIds.clear();
    answeredQuitTokens.clear();
    useRecordingStore.getState().reset();
    useTranscriptStore.getState().clear();
    usePlayerStore.getState().clearRequest();
    useModelStore.getState().resetForTests();
    useMemoryStore.getState().resetForTests();
    useAgendaStore.getState().resetForTests();
    useDetectStore.getState().resetForTests();
    useWorkflowStore.getState().resetForTests();
    useCopilotStore.getState().resetForTests();
    useSpacesStore.getState().resetForTests();
    useInboxStore.getState().resetForTests();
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
      savedRawNotes: "",
      externalConflict: false,
      enhancedNotes: null,
      enhancedOrigins: [],
      anchors: [],
      speakers: [],
      attendees: [],
      knownSpeakers: [],
      notesVersion: 0,
      notesReloads: 0,
      isDirty: false,
      saveStatus: "idle",
      saveError: null,
      importProgress: {},
      activeTab: "notes",
      activeRail: "transcript",
      activeView: "meeting",
      commandPaletteOpen: false,
      settingsOpen: false,
      settingsTab: "general",
      permissionDialog: null,
      confirmDialog: null,
      spacesDialogOpen: false,
      moveMeetingId: null,
      retranscribeMeetingId: null,
      retranscribingMeetingId: null,
      vaultStatus: null,
      isEnhancing: false,
      isRecordingActionPending: false,
      noticeError: null,
      insightWarning: null,
      speakerError: null,
      liveAnnouncement: "",
    });
  },
}));

// A recipe chosen in Recipes counts for the meeting it was chosen in, until another one opens.
useAppStore.subscribe((state, previous) => {
  if (state.activeMeetingId === previous.activeMeetingId) return;
  const choice = useWorkflowStore.getState().recipeChoice;
  if (choice && choice.meetingId !== state.activeMeetingId) {
    useWorkflowStore.setState({ recipeChoice: null });
  }
});

// Choosing an upcoming event opens its brief in the meeting workspace.
useAgendaStore.subscribe((state, previous) => {
  if (state.selectedEventId === null || state.selectedEventId === previous.selectedEventId) return;
  if (useAppStore.getState().activeView !== "meeting") {
    useAppStore.setState({ activeView: "meeting" });
  }
});
