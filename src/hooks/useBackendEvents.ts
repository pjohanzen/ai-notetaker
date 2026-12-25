import { useEffect } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { isAudioFilePath } from "../lib/audio";
import { emitAudioLevel } from "../lib/levelBus";
import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore } from "../stores/appStore";
import { useCopilotStore } from "../stores/copilotStore";
import { useDetectStore } from "../stores/detectStore";
import { useInboxStore } from "../stores/inboxStore";
import { useModelStore } from "../stores/modelStore";
import { useRecordingStore } from "../stores/recordingStore";
import { useSpacesStore } from "../stores/spacesStore";
import { useTranscriptStore } from "../stores/transcriptStore";
import { useWorkflowStore } from "../stores/workflowStore";
import { on } from "../types/ipc";

type Unlisten = () => void;

function attach(
  promise: Promise<Unlisten>,
  state: { cancelled: boolean; unlisteners: Unlisten[] },
): void {
  promise
    .then((unlisten) => {
      if (state.cancelled) {
        unlisten();
      } else {
        state.unlisteners.push(unlisten);
      }
    })
    .catch(() => {
      // Listener unavailable (for example, outside a Tauri webview in unit tests).
    });
}

export function useBackendEvents(onDragStateChange: (dragging: boolean) => void): void {
  useEffect(() => {
    const lifecycle = { cancelled: false, unlisteners: [] as Unlisten[] };

    attach(
      on("audio-level", (payload) => {
        // Direct DOM meter update via subscriber bus: no React state update per level event.
        emitAudioLevel(payload);
        // Only updates React state when the displayed whole second changes.
        useRecordingStore.getState().setElapsedFromMs(payload.elapsed_ms);
      }),
      lifecycle,
    );

    attach(
      on("capture-warning", (payload) => {
        useRecordingStore.getState().addWarning(payload);
        useAppStore.getState().announce(payload.message);
      }),
      lifecycle,
    );

    attach(
      on("recording-state", (payload) => {
        useRecordingStore.getState().applyRecordingState(payload);
        if (payload.meeting_id === null) {
          useCopilotStore.getState().clearSuggestions();
        }
      }),
      lifecycle,
    );

    attach(
      on("transcript-segment", (payload) => {
        useTranscriptStore.getState().upsertSegment(payload);
      }),
      lifecycle,
    );

    attach(
      on("stt-status", (payload) => {
        useTranscriptStore.getState().setSttStatus(payload);
        if (payload.connection === "failed" && payload.message) {
          useAppStore.getState().announce(payload.message);
        }
      }),
      lifecycle,
    );

    attach(
      on("import-progress", (payload) => {
        void useAppStore.getState().handleImportProgress(payload);
      }),
      lifecycle,
    );

    attach(
      on("model-progress", (payload) => {
        useModelStore.getState().applyProgress(payload);
      }),
      lifecycle,
    );

    attach(
      on("meeting-insights", (payload) => {
        void useAppStore.getState().handleMeetingInsights(payload);
      }),
      lifecycle,
    );

    attach(
      on("calendar-changed", () => {
        void useAgendaStore.getState().refreshCalendar();
      }),
      lifecycle,
    );

    attach(
      on("brief-ready", (payload) => {
        useAgendaStore.getState().setReadyBrief(payload);
        useAppStore.getState().announce(`${payload.event.title} is starting soon`);
      }),
      lifecycle,
    );

    attach(
      on("copilot-context", (payload) => {
        useCopilotStore.getState().applyCopilotContext(payload);
      }),
      lifecycle,
    );

    attach(
      on("agenda-suggestion", (payload) => {
        useCopilotStore.getState().applyAgendaSuggestion(payload);
      }),
      lifecycle,
    );

    attach(
      on("webhook-delivery", (payload) => {
        useWorkflowStore.getState().upsertDelivery(payload);
      }),
      lifecycle,
    );

    attach(
      on("meeting-detected", (payload) => {
        useDetectStore.getState().setDetection(payload);
      }),
      lifecycle,
    );

    attach(
      on("meeting-detection-cleared", (payload) => {
        useDetectStore.getState().clearDetection(payload.id);
      }),
      lifecycle,
    );

    attach(
      on("vault-meeting-updated", (payload) => {
        void useAppStore.getState().handleVaultMeetingUpdated(payload);
      }),
      lifecycle,
    );

    attach(
      on("recording-changed-outside", (payload) => {
        void useAppStore.getState().handleOutsideRecording(payload);
      }),
      lifecycle,
    );

    attach(
      on("inbox-status", (payload) => {
        useInboxStore.getState().applyStatus(payload);
      }),
      lifecycle,
    );

    attach(
      on("meeting-added", (payload) => {
        useAppStore.getState().addMeeting(payload);
      }),
      lifecycle,
    );

    attach(
      on("spaces-changed", () => {
        void useSpacesStore.getState().handleSpacesChanged();
      }),
      lifecycle,
    );

    attach(
      on("vault-status", (payload) => {
        useAppStore.getState().setVaultStatus(payload);
      }),
      lifecycle,
    );

    attach(
      on("voice-typing-status", (payload) => {
        const message = payload.message?.trim();
        if (message) {
          useAppStore.getState().announce(message);
        } else if (payload.clipboard_fallback) {
          useAppStore.getState().announce("Dictation copied — press Cmd+V");
        }
      }),
      lifecycle,
    );

    attach(
      on("flush-before-quit", ({ token }) => {
        void useAppStore.getState().flushBeforeQuit(token);
      }),
      lifecycle,
    );

    try {
      const webview = getCurrentWebview();
      attach(
        webview.onDragDropEvent((event) => {
          if (event.payload.type === "enter") {
            onDragStateChange(true);
          } else if (event.payload.type === "leave") {
            onDragStateChange(false);
          } else if (event.payload.type === "drop") {
            onDragStateChange(false);
            const audioPaths = event.payload.paths.filter(isAudioFilePath);
            if (audioPaths.length === 0) {
              useAppStore
                .getState()
                .announce("No supported audio files found in dropped items");
              return;
            }
            for (const path of audioPaths) {
              void useAppStore.getState().importAudio(path);
            }
          }
        }),
        lifecycle,
      );
    } catch {
      // Not running inside a Tauri webview.
    }

    try {
      const win = getCurrentWindow();
      attach(
        win.onCloseRequested(async (event) => {
          const settings = useAppStore.getState().settings;
          const keepRunningInTray = Boolean(
            settings?.tray_enabled && settings?.keep_running_in_tray,
          );
          if (keepRunningInTray) {
            // Must run synchronously before any await: Tauri's JS wrapper calls destroy()
            // whenever isPreventDefault() is false after this handler resolves.
            event.preventDefault();
            await useAppStore.getState().flushRawNotes();
            return;
          }
          // Unless prevented, the same wrapper closes the window once this returns.
          if (!(await useAppStore.getState().leaveNotes(() => void win.destroy()))) {
            event.preventDefault();
          }
        }),
        lifecycle,
      );
    } catch {
      // Not running inside a Tauri window.
    }

    return () => {
      lifecycle.cancelled = true;
      for (const unlisten of lifecycle.unlisteners) {
        unlisten();
      }
      lifecycle.unlisteners = [];
    };
  }, [onDragStateChange]);
}
