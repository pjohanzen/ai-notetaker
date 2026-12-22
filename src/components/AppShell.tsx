import { useCallback, useEffect, useState } from "react";
import { useAutosave } from "../hooks/useAutosave";
import { useBackendEvents } from "../hooks/useBackendEvents";
import { useAppStore } from "../stores/appStore";
import { AudioPlayer } from "./AudioPlayer";
import { ConfirmDialog } from "./ConfirmDialog";
import { EnhancedNotes } from "./EnhancedNotes";
import { FirstRunVault } from "./FirstRunVault";
import { InlineStatusBar } from "./InlineStatusBar";
import { NotesEditor } from "./NotesEditor";
import { PermissionDialog } from "./PermissionDialog";
import { SettingsDialog } from "./SettingsDialog";
import { Sidebar } from "./Sidebar";
import { TopBar } from "./TopBar";
import { TranscriptRail } from "./TranscriptRail";

export function AppShell() {
  const bootstrapped = useAppStore((s) => s.bootstrapped);
  const bootstrap = useAppStore((s) => s.bootstrap);
  const settings = useAppStore((s) => s.settings);
  const activeMeeting = useAppStore((s) => s.activeMeeting);
  const loadingMeetingDetail = useAppStore((s) => s.loadingMeetingDetail);
  const activeTab = useAppStore((s) => s.activeTab);
  const setActiveTab = useAppStore((s) => s.setActiveTab);
  const settingsOpen = useAppStore((s) => s.settingsOpen);
  const permissionDialog = useAppStore((s) => s.permissionDialog);
  const dismissPermissionDialog = useAppStore((s) => s.dismissPermissionDialog);
  const openPrivacySettings = useAppStore((s) => s.openPrivacySettings);
  const retryPermissions = useAppStore((s) => s.retryPermissions);
  const confirmDialog = useAppStore((s) => s.confirmDialog);
  const setConfirmDialog = useAppStore((s) => s.setConfirmDialog);
  const startRecording = useAppStore((s) => s.startRecording);
  const liveAnnouncement = useAppStore((s) => s.liveAnnouncement);

  const [draggingFiles, setDraggingFiles] = useState(false);
  const handleDragStateChange = useCallback((dragging: boolean) => {
    setDraggingFiles(dragging);
  }, []);

  useBackendEvents(handleDragStateChange);
  useAutosave();

  useEffect(() => {
    void bootstrap();
  }, [bootstrap]);

  const needsVault = bootstrapped && settings !== null && !settings.vault_path;

  const handleTabKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
      e.preventDefault();
      const next = activeTab === "notes" ? "enhanced" : "notes";
      setActiveTab(next);
      document.getElementById(next === "notes" ? "tab-notes" : "tab-enhanced")?.focus();
    }
  };

  return (
    <div
      className={`relative flex h-full w-full overflow-hidden bg-paper text-ink ${
        draggingFiles ? "outline-2 outline-dashed -outline-offset-4 outline-others" : ""
      }`}
    >
      <Sidebar />

      <div className="flex min-w-0 flex-1 flex-col">
        <TopBar />
        <InlineStatusBar />

        <div className="flex min-h-0 flex-1">
          <main className="flex min-w-0 flex-1 flex-col bg-paper">
            {needsVault ? (
              <FirstRunVault />
            ) : loadingMeetingDetail && !activeMeeting ? (
              <div className="flex flex-1 items-center justify-center text-sm text-muted">
                Loading meeting…
              </div>
            ) : !activeMeeting ? (
              <section className="flex flex-1 items-center justify-center p-8">
                <div className="w-full max-w-sm space-y-3">
                  <h1 className="font-notes text-title text-ink">No meeting open</h1>
                  <p className="text-sm text-muted">
                    Select a meeting from the sidebar, start recording, or drop an audio file
                    anywhere on this window.
                  </p>
                  <button
                    type="button"
                    onClick={() => void startRecording(null)}
                    className="rounded-control bg-ink px-3.5 py-1.5 text-sm font-medium text-paper hover:opacity-90"
                  >
                    Start
                  </button>
                </div>
              </section>
            ) : (
              <>
                <div
                  role="tablist"
                  aria-label="Note views"
                  onKeyDown={handleTabKeyDown}
                  className="flex h-9 shrink-0 items-center gap-4 border-b border-line px-4 pl-[68px]"
                >
                  <button
                    type="button"
                    role="tab"
                    id="tab-notes"
                    aria-selected={activeTab === "notes"}
                    aria-controls="panel-notes"
                    tabIndex={activeTab === "notes" ? 0 : -1}
                    onClick={() => setActiveTab("notes")}
                    className={`h-full border-b-2 text-xs font-medium ${
                      activeTab === "notes"
                        ? "border-ink text-ink"
                        : "border-transparent text-muted hover:text-ink"
                    }`}
                  >
                    My notes
                  </button>
                  <button
                    type="button"
                    role="tab"
                    id="tab-enhanced"
                    aria-selected={activeTab === "enhanced"}
                    aria-controls="panel-enhanced"
                    tabIndex={activeTab === "enhanced" ? 0 : -1}
                    onClick={() => setActiveTab("enhanced")}
                    className={`h-full border-b-2 text-xs font-medium ${
                      activeTab === "enhanced"
                        ? "border-ink text-ink"
                        : "border-transparent text-muted hover:text-ink"
                    }`}
                  >
                    Enhanced notes
                  </button>
                </div>

                {activeTab === "notes" ? (
                  <div
                    role="tabpanel"
                    id="panel-notes"
                    aria-labelledby="tab-notes"
                    className="flex min-h-0 flex-1 flex-col"
                  >
                    <NotesEditor />
                  </div>
                ) : (
                  <div
                    role="tabpanel"
                    id="panel-enhanced"
                    aria-labelledby="tab-enhanced"
                    className="flex min-h-0 flex-1 flex-col"
                  >
                    <EnhancedNotes />
                  </div>
                )}
              </>
            )}
          </main>

          {!needsVault && activeMeeting ? <TranscriptRail /> : null}
        </div>

        <AudioPlayer />
      </div>

      {draggingFiles ? (
        <div
          aria-hidden="true"
          className="pointer-events-none fixed inset-0 z-40 flex items-center justify-center bg-paper/80"
        >
          <p className="rounded-panel border border-line bg-raised px-5 py-3 text-sm font-medium text-ink">
            Drop audio file to import
          </p>
        </div>
      ) : null}

      <div className="sr-only" aria-live="polite" aria-atomic="true">
        {liveAnnouncement}
      </div>

      {settingsOpen ? <SettingsDialog /> : null}

      {permissionDialog ? (
        <PermissionDialog
          missing={permissionDialog.missing}
          message={permissionDialog.message}
          onOpenSettings={(pane) => void openPrivacySettings(pane)}
          onRetry={() => void retryPermissions()}
          onClose={dismissPermissionDialog}
        />
      ) : null}

      {confirmDialog ? (
        <ConfirmDialog
          title={confirmDialog.title}
          body={confirmDialog.body}
          confirmLabel={confirmDialog.confirmLabel}
          onConfirm={confirmDialog.onConfirm}
          onCancel={() => setConfirmDialog(null)}
        />
      ) : null}
    </div>
  );
}
