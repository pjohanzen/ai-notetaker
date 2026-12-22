import { create } from "zustand";
import { formatAppError } from "../lib/errors";
import { api, type ModelId, type ModelInfo, type ModelProgress } from "../types/ipc";

interface ModelStoreState {
  models: ModelInfo[];
  loading: boolean;
  listError: string | null;
  progressById: Partial<Record<ModelId, ModelProgress>>;
  errorsById: Partial<Record<ModelId, string>>;

  loadModels: () => Promise<void>;
  downloadModel: (id: ModelId) => Promise<void>;
  cancelDownload: (id: ModelId) => Promise<void>;
  deleteModel: (id: ModelId) => Promise<void>;
  applyProgress: (progress: ModelProgress) => void;
  resetForTests: () => void;
}

let listSeq = 0;

export const useModelStore = create<ModelStoreState>((set) => ({
  models: [],
  loading: false,
  listError: null,
  progressById: {},
  errorsById: {},

  loadModels: async () => {
    const seq = ++listSeq;
    set({ loading: true, listError: null });
    try {
      const models = await api.listModels();
      if (seq !== listSeq) return;
      set({ models: Array.isArray(models) ? models : [], loading: false });
    } catch (error) {
      if (seq !== listSeq) return;
      set({
        loading: false,
        listError: formatAppError(error, "Could not list local models").message,
      });
    }
  },

  downloadModel: async (id) => {
    set((state) => {
      const nextErrors = { ...state.errorsById };
      delete nextErrors[id];
      const models = state.models.map((m) =>
        m.id === id ? { ...m, status: { state: "downloading" as const, received_bytes: 0 } } : m,
      );
      return { errorsById: nextErrors, models };
    });

    try {
      const models = await api.downloadModel(id);
      set((state) => {
        const nextProgress = { ...state.progressById };
        delete nextProgress[id];
        return {
          models: Array.isArray(models) ? models : state.models,
          progressById: nextProgress,
        };
      });
    } catch (error) {
      const message = formatAppError(error, "Could not download model").message;
      set((state) => {
        const nextProgress = { ...state.progressById };
        delete nextProgress[id];
        const models = state.models.map((m) =>
          m.id === id && m.status.state === "downloading"
            ? { ...m, status: { state: "not_installed" as const } }
            : m,
        );
        return {
          models,
          progressById: nextProgress,
          errorsById: { ...state.errorsById, [id]: message },
        };
      });
    }
  },

  cancelDownload: async (id) => {
    try {
      await api.cancelModelDownload(id);
    } catch (error) {
      const message = formatAppError(error, "Could not cancel download").message;
      set((state) => ({
        errorsById: { ...state.errorsById, [id]: message },
      }));
    }
  },

  deleteModel: async (id) => {
    set((state) => {
      const nextErrors = { ...state.errorsById };
      delete nextErrors[id];
      return { errorsById: nextErrors };
    });
    try {
      const models = await api.deleteModel(id);
      set((state) => {
        const nextProgress = { ...state.progressById };
        delete nextProgress[id];
        return {
          models: Array.isArray(models) ? models : state.models,
          progressById: nextProgress,
        };
      });
    } catch (error) {
      const message = formatAppError(error, "Could not delete model").message;
      set((state) => ({
        errorsById: { ...state.errorsById, [id]: message },
      }));
    }
  },

  applyProgress: (progress) => {
    set((state) => {
      const nextProgress = { ...state.progressById };
      if (progress.status.state === "downloading") {
        nextProgress[progress.id] = progress;
      } else {
        delete nextProgress[progress.id];
      }

      const nextErrors = { ...state.errorsById };
      if (progress.message) {
        nextErrors[progress.id] = progress.message;
      } else if (
        progress.status.state === "installed" ||
        progress.status.state === "downloading"
      ) {
        delete nextErrors[progress.id];
      }

      const models = state.models.map((m) =>
        m.id === progress.id ? { ...m, status: progress.status } : m,
      );

      return {
        models,
        progressById: nextProgress,
        errorsById: nextErrors,
      };
    });
  },

  resetForTests: () => {
    listSeq = 0;
    set({
      models: [],
      loading: false,
      listError: null,
      progressById: {},
      errorsById: {},
    });
  },
}));
