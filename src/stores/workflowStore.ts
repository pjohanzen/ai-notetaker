import { create } from "zustand";
import { formatAppError } from "../lib/errors";
import { buildCloudBlockedBody, buildWebhookCloudBlockedBody } from "../lib/privacy";
import {
  api,
  isAppError,
  type Recipe,
  type RecipeDraft,
  type RecipeRun,
  type Webhook,
  type WebhookDelivery,
  type WebhookDraft,
  type WebhookSecret,
} from "../types/ipc";
import { useAppStore } from "./appStore";

const MAX_DELIVERIES = 50;

interface WorkflowStoreState {
  recipes: Recipe[];
  loadingRecipes: boolean;
  recipeError: string | null;

  runsMeetingId: string | null;
  runs: RecipeRun[];
  loadingRuns: boolean;
  runningRecipe: boolean;
  runError: string | null;

  webhooks: Webhook[];
  loadingWebhooks: boolean;
  webhookError: string | null;

  deliveries: WebhookDelivery[];
  loadingDeliveries: boolean;
  deliveryError: string | null;

  /** The recipe the person chose in Recipes; it counts until another meeting opens. */
  recipeChoice: { meetingId: string; recipeId: string } | null;
  chooseRecipe: (meetingId: string, recipeId: string) => void;

  loadRecipes: () => Promise<void>;
  createRecipe: (draft: RecipeDraft) => Promise<Recipe | null>;
  updateRecipe: (id: string, draft: RecipeDraft) => Promise<Recipe | null>;
  deleteRecipe: (id: string) => Promise<boolean>;

  loadRecipeRuns: (meetingId: string) => Promise<void>;
  runRecipe: (meetingId: string, recipeId: string, allowCloud?: boolean) => Promise<RecipeRun | null>;
  deleteRecipeRun: (id: string) => Promise<boolean>;

  loadWebhooks: () => Promise<void>;
  /**
   * Returns `WebhookSecret` directly to the caller component so `signing_secret`
   * never enters store state.
   */
  createWebhook: (draft: WebhookDraft) => Promise<WebhookSecret | null>;
  updateWebhook: (id: string, draft: WebhookDraft) => Promise<Webhook | null>;
  deleteWebhook: (id: string) => Promise<boolean>;
  /**
   * Returns `WebhookSecret` directly to the caller component so `signing_secret`
   * never enters store state.
   */
  rotateWebhookSecret: (id: string) => Promise<WebhookSecret | null>;
  sendTestWebhook: (webhookId: string) => Promise<WebhookDelivery | null>;
  sendWebhook: (
    webhookId: string,
    meetingId: string,
    recipeRunId: string | null,
    allowCloud?: boolean,
  ) => Promise<{ delivery: WebhookDelivery | null; error: string | null }>;
  retryWebhookDelivery: (deliveryId: string, allowCloud?: boolean) => Promise<boolean>;
  loadDeliveries: (webhookId?: string | null) => Promise<void>;
  upsertDelivery: (delivery: WebhookDelivery) => void;
  clearWebhookError: () => void;

  resetForTests: () => void;
}

let recipesSeq = 0;
let runsSeq = 0;
let webhooksSeq = 0;
let deliveriesSeq = 0;

function sortRunsNewestFirst(runs: RecipeRun[]): RecipeRun[] {
  return runs.slice().sort((a, b) => b.created_at.localeCompare(a.created_at));
}

function upsertDeliveryList(
  list: WebhookDelivery[],
  incoming: WebhookDelivery,
): WebhookDelivery[] {
  const index = list.findIndex((d) => d.id === incoming.id);
  if (index !== -1) {
    const next = list.slice();
    next[index] = incoming;
    return next;
  }
  return [incoming, ...list].slice(0, MAX_DELIVERIES);
}

export const useWorkflowStore = create<WorkflowStoreState>((set, get) => ({
  recipes: [],
  loadingRecipes: false,
  recipeError: null,

  runsMeetingId: null,
  runs: [],
  loadingRuns: false,
  runningRecipe: false,
  runError: null,

  webhooks: [],
  loadingWebhooks: false,
  webhookError: null,

  deliveries: [],
  loadingDeliveries: false,
  deliveryError: null,

  recipeChoice: null,
  chooseRecipe: (meetingId, recipeId) => set({ recipeChoice: { meetingId, recipeId } }),

  loadRecipes: async () => {
    const seq = ++recipesSeq;
    set({ loadingRecipes: true, recipeError: null });
    try {
      const list = await api.listRecipes();
      if (seq !== recipesSeq) return;
      set({
        recipes: Array.isArray(list) ? list : [],
        loadingRecipes: false,
        recipeError: null,
      });
    } catch (error) {
      if (seq !== recipesSeq) return;
      set({
        loadingRecipes: false,
        recipeError: formatAppError(error, "Could not load recipes").message,
      });
    }
  },

  createRecipe: async (draft) => {
    set({ recipeError: null });
    try {
      const created = await api.createRecipe(draft);
      set((state) => ({ recipes: [...state.recipes, created] }));
      useAppStore.getState().announce("Recipe saved");
      return created;
    } catch (error) {
      set({ recipeError: formatAppError(error, "Could not save recipe").message });
      return null;
    }
  },

  updateRecipe: async (id, draft) => {
    set({ recipeError: null });
    try {
      const updated = await api.updateRecipe(id, draft);
      set((state) => ({
        recipes: state.recipes.map((r) => (r.id === id ? updated : r)),
      }));
      useAppStore.getState().announce("Recipe updated");
      return updated;
    } catch (error) {
      set({ recipeError: formatAppError(error, "Could not update recipe").message });
      return null;
    }
  },

  deleteRecipe: async (id) => {
    set({ recipeError: null });
    try {
      await api.deleteRecipe(id);
      set((state) => ({
        recipes: state.recipes.filter((r) => r.id !== id),
      }));
      useAppStore.getState().announce("Recipe deleted");
      return true;
    } catch (error) {
      set({ recipeError: formatAppError(error, "Could not delete recipe").message });
      return false;
    }
  },

  loadRecipeRuns: async (meetingId) => {
    const seq = ++runsSeq;
    set((state) => ({
      loadingRuns: true,
      runsMeetingId: meetingId,
      runs: state.runsMeetingId === meetingId ? state.runs : [],
      runError: null,
    }));
    try {
      const list = await api.listRecipeRuns(meetingId);
      if (seq !== runsSeq) return;
      set({
        runs: Array.isArray(list) ? sortRunsNewestFirst(list) : [],
        loadingRuns: false,
        runError: null,
      });
    } catch (error) {
      if (seq !== runsSeq) return;
      set({
        loadingRuns: false,
        runError: formatAppError(error, "Could not load recipe runs").message,
      });
    }
  },

  runRecipe: async (meetingId, recipeId, allowCloud = false) => {
    if (get().runningRecipe) return null;
    set({ runningRecipe: true, runError: null });
    try {
      const run = await api.runRecipe(meetingId, recipeId, allowCloud);
      set((state) => ({
        runningRecipe: false,
        runs:
          state.runsMeetingId === meetingId
            ? sortRunsNewestFirst([run, ...state.runs.filter((r) => r.id !== run.id)])
            : state.runs,
      }));
      useAppStore.getState().announce("Recipe finished");
      return run;
    } catch (error) {
      if (isAppError(error) && error.kind === "cloud_blocked" && !allowCloud) {
        const settings = useAppStore.getState().settings;
        set({ runningRecipe: false });
        useAppStore.getState().setConfirmDialog({
          title: "Send this meeting once?",
          body: buildCloudBlockedBody("this meeting's transcript and your notes", settings),
          confirmLabel: "Send once",
          destructive: false,
          onConfirm: async () => {
            void get().runRecipe(meetingId, recipeId, true);
          },
        });
        return null;
      }
      set({
        runningRecipe: false,
        runError: formatAppError(error, "Could not run recipe").message,
      });
      return null;
    }
  },

  deleteRecipeRun: async (id) => {
    set({ runError: null });
    try {
      await api.deleteRecipeRun(id);
      set((state) => ({
        runs: state.runs.filter((r) => r.id !== id),
      }));
      useAppStore.getState().announce("Recipe output deleted");
      return true;
    } catch (error) {
      set({ runError: formatAppError(error, "Could not delete recipe output").message });
      return false;
    }
  },

  loadWebhooks: async () => {
    const seq = ++webhooksSeq;
    set({ loadingWebhooks: true, webhookError: null });
    try {
      const list = await api.listWebhooks();
      if (seq !== webhooksSeq) return;
      set({
        webhooks: Array.isArray(list) ? list : [],
        loadingWebhooks: false,
        webhookError: null,
      });
    } catch (error) {
      if (seq !== webhooksSeq) return;
      set({
        loadingWebhooks: false,
        webhookError: formatAppError(error, "Could not load webhooks").message,
      });
    }
  },

  createWebhook: async (draft) => {
    set({ webhookError: null });
    try {
      const secret = await api.createWebhook(draft);
      set((state) => ({ webhooks: [...state.webhooks, secret.webhook] }));
      useAppStore.getState().announce("Webhook created");
      return secret;
    } catch (error) {
      set({ webhookError: formatAppError(error, "Could not create webhook").message });
      return null;
    }
  },

  updateWebhook: async (id, draft) => {
    set({ webhookError: null });
    try {
      const updated = await api.updateWebhook(id, draft);
      set((state) => ({
        webhooks: state.webhooks.map((w) => (w.id === id ? updated : w)),
      }));
      useAppStore.getState().announce("Webhook updated");
      return updated;
    } catch (error) {
      set({ webhookError: formatAppError(error, "Could not update webhook").message });
      return null;
    }
  },

  deleteWebhook: async (id) => {
    set({ webhookError: null });
    try {
      await api.deleteWebhook(id);
      set((state) => ({
        webhooks: state.webhooks.filter((w) => w.id !== id),
      }));
      useAppStore.getState().announce("Webhook deleted");
      return true;
    } catch (error) {
      set({ webhookError: formatAppError(error, "Could not delete webhook").message });
      return false;
    }
  },

  rotateWebhookSecret: async (id) => {
    set({ webhookError: null });
    try {
      const secret = await api.rotateWebhookSecret(id);
      set((state) => ({
        webhooks: state.webhooks.map((w) => (w.id === id ? secret.webhook : w)),
      }));
      useAppStore.getState().announce("New signing secret created");
      return secret;
    } catch (error) {
      set({ webhookError: formatAppError(error, "Could not create new signing secret").message });
      return null;
    }
  },

  sendTestWebhook: async (webhookId) => {
    set({ webhookError: null });
    try {
      const delivery = await api.sendTestWebhook(webhookId);
      set((state) => ({
        deliveries: upsertDeliveryList(state.deliveries, delivery),
      }));
      return delivery;
    } catch (error) {
      set({ webhookError: formatAppError(error, "Could not send test payload").message });
      return null;
    }
  },

  sendWebhook: async (webhookId, meetingId, recipeRunId, allowCloud = false) => {
    try {
      const delivery = await api.sendWebhook(webhookId, meetingId, recipeRunId, allowCloud);
      set((state) => ({
        deliveries: upsertDeliveryList(state.deliveries, delivery),
      }));
      return { delivery, error: null };
    } catch (error) {
      if (isAppError(error) && error.kind === "privacy_locked") {
        // Local-Only meetings can never leave this Mac: offer no override.
        return {
          delivery: null,
          error: formatAppError(error, "Could not send to webhook").message,
        };
      }
      if (isAppError(error) && error.kind === "cloud_blocked" && !allowCloud) {
        const webhook = get().webhooks.find((w) => w.id === webhookId);
        const url = webhook?.url ?? "the configured webhook";
        useAppStore.getState().setConfirmDialog({
          title: "Send to webhook once?",
          body: buildWebhookCloudBlockedBody(
            url,
            "this meeting's title, date, attendees, this output, and open commitments (never audio)",
          ),
          confirmLabel: "Send once",
          destructive: false,
          onConfirm: async () => {
            await get().sendWebhook(webhookId, meetingId, recipeRunId, true);
          },
        });
        return { delivery: null, error: null };
      }
      return {
        delivery: null,
        error: formatAppError(error, "Could not send to webhook").message,
      };
    }
  },

  retryWebhookDelivery: async (deliveryId, allowCloud = false) => {
    set({ deliveryError: null });
    try {
      const delivery = await api.retryWebhookDelivery(deliveryId, allowCloud);
      set((state) => ({
        deliveries: upsertDeliveryList(state.deliveries, delivery),
      }));
      return true;
    } catch (error) {
      if (isAppError(error) && error.kind === "cloud_blocked" && !allowCloud) {
        const existing = get().deliveries.find((d) => d.id === deliveryId);
        const webhook = existing
          ? get().webhooks.find((w) => w.id === existing.webhook_id)
          : undefined;
        useAppStore.getState().setConfirmDialog({
          title: "Retry webhook once?",
          body: buildWebhookCloudBlockedBody(
            webhook?.url ?? "the configured webhook",
            "this meeting's title, date, attendees, notes or recipe output, and open commitments (never audio)",
          ),
          confirmLabel: "Send once",
          destructive: false,
          onConfirm: async () => {
            await get().retryWebhookDelivery(deliveryId, true);
          },
        });
        return false;
      }
      set({
        deliveryError: formatAppError(error, "Could not retry delivery").message,
      });
      return false;
    }
  },

  loadDeliveries: async (webhookId = null) => {
    const seq = ++deliveriesSeq;
    set({ loadingDeliveries: true, deliveryError: null });
    try {
      const list = await api.listWebhookDeliveries(webhookId, MAX_DELIVERIES);
      if (seq !== deliveriesSeq) return;
      set({
        deliveries: Array.isArray(list) ? list.slice(0, MAX_DELIVERIES) : [],
        loadingDeliveries: false,
        deliveryError: null,
      });
    } catch (error) {
      if (seq !== deliveriesSeq) return;
      set({
        loadingDeliveries: false,
        deliveryError: formatAppError(error, "Could not load deliveries").message,
      });
    }
  },

  upsertDelivery: (delivery) => {
    set((state) => ({
      deliveries: upsertDeliveryList(state.deliveries, delivery),
    }));
  },

  clearWebhookError: () => set({ webhookError: null }),

  resetForTests: () => {
    recipesSeq = 0;
    runsSeq = 0;
    webhooksSeq = 0;
    deliveriesSeq = 0;
    set({
      recipes: [],
      loadingRecipes: false,
      recipeError: null,
      runsMeetingId: null,
      runs: [],
      loadingRuns: false,
      runningRecipe: false,
      runError: null,
      webhooks: [],
      loadingWebhooks: false,
      webhookError: null,
      deliveries: [],
      loadingDeliveries: false,
      deliveryError: null,
      recipeChoice: null,
    });
  },
}));
