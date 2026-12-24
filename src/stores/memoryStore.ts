import { create } from "zustand";
import { formatAppError } from "../lib/errors";
import { buildCloudBlockedBody } from "../lib/privacy";
import {
  api,
  isAppError,
  type ChatTurn,
  type Commitment,
  type CommitmentDraft,
  type CommitmentStatus,
  type MemoryAnswer,
  type MemoryStatus,
} from "../types/ipc";
import { useAgendaStore } from "./agendaStore";
import { useAppStore } from "./appStore";

export interface MemoryMessage {
  id: string;
  question: string;
  answer: MemoryAnswer | null;
  error: string | null;
  pending: boolean;
  /**
   * Asked in Local-Only mode, or with a one-time permission. A later question to a cloud
   * model must not carry this answer along as conversation history.
   */
  keepLocal: boolean;
  /** Where it was asked: `null` every meeting, `""` General, or a Space's path. */
  space: string | null;
}

/** What a repeated question carries, so "Send once" asks exactly what was blocked. */
export interface AskRetry {
  history: ChatTurn[];
  space: string | null;
}

interface MemoryStoreState {
  messages: MemoryMessage[];
  isAsking: boolean;
  askSpace: string | null;

  status: MemoryStatus | null;
  loadingStatus: boolean;
  updatingStatus: boolean;
  statusError: string | null;

  openCommitments: Commitment[];
  meetingCommitments: Commitment[];
  meetingCommitmentsId: string | null;
  loadingCommitments: boolean;
  commitmentError: string | null;

  ask: (question: string, allowCloud?: boolean, retry?: AskRetry) => Promise<void>;
  setAskSpace: (space: string | null) => void;
  loadStatus: () => Promise<void>;
  updateMemory: () => Promise<void>;

  loadOpenCommitments: () => Promise<void>;
  loadMeetingCommitments: (meetingId: string) => Promise<void>;
  createCommitment: (meetingId: string, draft: CommitmentDraft) => Promise<boolean>;
  updateCommitment: (id: string, draft: CommitmentDraft) => Promise<boolean>;
  toggleCommitmentStatus: (commitment: Commitment) => Promise<void>;
  deleteCommitment: (id: string) => Promise<boolean>;

  resetForTests: () => void;
}

const MAX_HISTORY_TURNS = 4;

let msgCounter = 0;
let askSeq = 0;
let statusSeq = 0;
let openCommitmentsSeq = 0;
let meetingCommitmentsSeq = 0;

function isLocalOnly(): boolean {
  return useAppStore.getState().settings?.privacy_mode === "local_only";
}

/** Turns asked in another Space are about other meetings, so they stay out. */
function recentHistory(messages: MemoryMessage[], space: string | null): ChatTurn[] {
  const localOnly = isLocalOnly();
  return messages
    .filter(
      (m): m is MemoryMessage & { answer: MemoryAnswer } =>
        m.answer !== null && m.space === space && (localOnly || !m.keepLocal),
    )
    .slice(-MAX_HISTORY_TURNS)
    .map((m) => ({
      question: m.question,
      answer: m.answer.text,
    }));
}

function replaceCommitment(list: Commitment[], updated: Commitment): Commitment[] {
  return list.map((c) => (c.id === updated.id ? updated : c));
}

export const useMemoryStore = create<MemoryStoreState>((set, get) => ({
  messages: [],
  isAsking: false,
  askSpace: null,

  status: null,
  loadingStatus: false,
  updatingStatus: false,
  statusError: null,

  openCommitments: [],
  meetingCommitments: [],
  meetingCommitmentsId: null,
  loadingCommitments: false,
  commitmentError: null,

  ask: async (rawQuestion, allowCloud = false, retry) => {
    const question = rawQuestion.trim();
    if (!question) return;
    if (get().isAsking) return;

    const space = retry ? retry.space : get().askSpace;
    const history = retry ? retry.history : recentHistory(get().messages, space);
    const seq = ++askSeq;
    const messageId = `mem-${++msgCounter}`;

    set((state) => ({
      isAsking: true,
      messages: [
        ...state.messages,
        {
          id: messageId,
          question,
          answer: null,
          error: null,
          pending: true,
          keepLocal: allowCloud || isLocalOnly(),
          space,
        },
      ],
    }));

    try {
      const answer = await api.askMemory(question, history, allowCloud, space);
      if (seq !== askSeq) return;
      set((state) => ({
        isAsking: false,
        messages: state.messages.map((m) =>
          m.id === messageId ? { ...m, answer, pending: false, error: null } : m,
        ),
      }));
      useAppStore.getState().announce("Answer ready");
    } catch (error) {
      if (seq !== askSeq) return;
      if (isAppError(error) && error.kind === "cloud_blocked" && !allowCloud) {
        // Remove the tentative turn so cancelling leaves nothing sent or hanging.
        set((state) => ({
          isAsking: false,
          messages: state.messages.filter((m) => m.id !== messageId),
        }));
        const settings = useAppStore.getState().settings;
        useAppStore.getState().setConfirmDialog({
          title: "Send this question once?",
          body: buildCloudBlockedBody(
            history.length > 0
              ? "your question, the last turns of this conversation and the matching meeting passages"
              : "your question and the matching meeting passages",
            settings,
          ),
          confirmLabel: "Send once",
          destructive: false,
          // Not awaited: the dialog closes and the panel shows that it is looking.
          onConfirm: async () => {
            void get().ask(question, true, { history, space });
          },
        });
        return;
      }

      const message = formatAppError(error, "Could not search your meetings").message;
      set((state) => ({
        isAsking: false,
        messages: state.messages.map((m) =>
          m.id === messageId ? { ...m, pending: false, error: message } : m,
        ),
      }));
    }
  },

  setAskSpace: (askSpace) => set({ askSpace }),

  loadStatus: async () => {
    const seq = ++statusSeq;
    set({ loadingStatus: true, statusError: null });
    try {
      const status = await api.memoryStatus();
      if (seq !== statusSeq) return;
      set({ status: status ?? null, loadingStatus: false, statusError: null });
    } catch (error) {
      if (seq !== statusSeq) return;
      set({
        loadingStatus: false,
        statusError: formatAppError(error, "Could not check search index").message,
      });
    }
  },

  updateMemory: async () => {
    if (get().updatingStatus) return;
    set({ updatingStatus: true, statusError: null });
    try {
      const status = await api.updateMemory();
      set({ status, updatingStatus: false, statusError: null });
      useAppStore.getState().announce("Search index updated");
    } catch (error) {
      set({
        updatingStatus: false,
        statusError: formatAppError(error, "Could not update search index").message,
      });
    }
  },

  loadOpenCommitments: async () => {
    const seq = ++openCommitmentsSeq;
    try {
      const openCommitments = await api.listCommitments({ status: "open" });
      if (seq !== openCommitmentsSeq) return;
      set({ openCommitments: Array.isArray(openCommitments) ? openCommitments : [] });
    } catch (error) {
      if (seq !== openCommitmentsSeq) return;
      set({
        commitmentError: formatAppError(error, "Could not load commitments").message,
      });
    }
  },

  loadMeetingCommitments: async (meetingId) => {
    const seq = ++meetingCommitmentsSeq;
    set((state) => ({
      loadingCommitments: true,
      meetingCommitmentsId: meetingId,
      // Never show one meeting's commitments under another.
      meetingCommitments:
        state.meetingCommitmentsId === meetingId ? state.meetingCommitments : [],
      commitmentError: null,
    }));
    try {
      const meetingCommitments = await api.listCommitments({ meeting_id: meetingId });
      if (seq !== meetingCommitmentsSeq) return;
      set({
        meetingCommitments: Array.isArray(meetingCommitments) ? meetingCommitments : [],
        loadingCommitments: false,
        commitmentError: null,
      });
    } catch (error) {
      if (seq !== meetingCommitmentsSeq) return;
      set({
        loadingCommitments: false,
        commitmentError: formatAppError(error, "Could not load commitments").message,
      });
    }
  },

  createCommitment: async (meetingId, draft) => {
    set({ commitmentError: null });
    try {
      const created = await api.createCommitment(meetingId, draft);
      set((state) => ({
        meetingCommitments:
          state.meetingCommitmentsId === meetingId
            ? [...state.meetingCommitments, created]
            : state.meetingCommitments,
        openCommitments:
          created.status === "open"
            ? [...state.openCommitments, created]
            : state.openCommitments,
      }));
      useAppStore.getState().announce("Commitment added");
      return true;
    } catch (error) {
      set({
        commitmentError: formatAppError(error, "Could not add commitment").message,
      });
      return false;
    }
  },

  updateCommitment: async (id, draft) => {
    set({ commitmentError: null });
    try {
      const updated = await api.updateCommitment(id, draft);
      set((state) => ({
        meetingCommitments: replaceCommitment(state.meetingCommitments, updated),
        openCommitments:
          updated.status === "open"
            ? state.openCommitments.some((c) => c.id === id)
              ? replaceCommitment(state.openCommitments, updated)
              : [...state.openCommitments, updated]
            : state.openCommitments.filter((c) => c.id !== id),
      }));
      return true;
    } catch (error) {
      set({
        commitmentError: formatAppError(error, "Could not update commitment").message,
      });
      return false;
    }
  },

  toggleCommitmentStatus: async (commitment) => {
    const prevStatus: CommitmentStatus = commitment.status;
    const nextStatus: CommitmentStatus = prevStatus === "open" ? "done" : "open";
    const optimistic: Commitment = { ...commitment, status: nextStatus };

    set((state) => ({
      commitmentError: null,
      meetingCommitments: replaceCommitment(state.meetingCommitments, optimistic),
      openCommitments:
        nextStatus === "open"
          ? state.openCommitments.some((c) => c.id === commitment.id)
            ? replaceCommitment(state.openCommitments, optimistic)
            : [...state.openCommitments, optimistic]
          : state.openCommitments.filter((c) => c.id !== commitment.id),
    }));
    useAgendaStore.getState().syncCommitmentStatus(commitment.id, nextStatus);

    try {
      const saved = await api.setCommitmentStatus(commitment.id, nextStatus);
      set((state) => ({
        meetingCommitments: replaceCommitment(state.meetingCommitments, saved),
        openCommitments:
          saved.status === "open"
            ? state.openCommitments.some((c) => c.id === saved.id)
              ? replaceCommitment(state.openCommitments, saved)
              : [...state.openCommitments, saved]
            : state.openCommitments.filter((c) => c.id !== saved.id),
      }));
      useAgendaStore.getState().syncCommitmentStatus(saved.id, saved.status);
    } catch (error) {
      // Roll back both views to the previous status and surface the error.
      const reverted: Commitment = { ...commitment, status: prevStatus };
      set((state) => ({
        commitmentError: formatAppError(error, "Could not update commitment").message,
        meetingCommitments: replaceCommitment(state.meetingCommitments, reverted),
        openCommitments:
          prevStatus === "open"
            ? state.openCommitments.some((c) => c.id === reverted.id)
              ? replaceCommitment(state.openCommitments, reverted)
              : [...state.openCommitments, reverted]
            : state.openCommitments.filter((c) => c.id !== reverted.id),
      }));
      useAgendaStore.getState().syncCommitmentStatus(commitment.id, prevStatus);
    }
  },

  deleteCommitment: async (id) => {
    set({ commitmentError: null });
    try {
      await api.deleteCommitment(id);
      set((state) => ({
        meetingCommitments: state.meetingCommitments.filter((c) => c.id !== id),
        openCommitments: state.openCommitments.filter((c) => c.id !== id),
      }));
      useAppStore.getState().announce("Commitment deleted");
      return true;
    } catch (error) {
      set({
        commitmentError: formatAppError(error, "Could not delete commitment").message,
      });
      return false;
    }
  },

  resetForTests: () => {
    msgCounter = 0;
    askSeq = 0;
    statusSeq = 0;
    openCommitmentsSeq = 0;
    meetingCommitmentsSeq = 0;
    set({
      messages: [],
      isAsking: false,
      askSpace: null,
      status: null,
      loadingStatus: false,
      updatingStatus: false,
      statusError: null,
      openCommitments: [],
      meetingCommitments: [],
      meetingCommitmentsId: null,
      loadingCommitments: false,
      commitmentError: null,
    });
  },
}));
