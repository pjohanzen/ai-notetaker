import { Suspense, useCallback, useEffect, useState } from "react";
import { useAutosave } from "../hooks/useAutosave";
import { useBackendEvents } from "../hooks/useBackendEvents";
import { useMarkerShortcuts } from "../hooks/useMarkerShortcuts";
import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore, type NotesTab } from "../stores/appStore";
import { useMemoryStore } from "../stores/memoryStore";
import { AudioPlayer } from "./AudioPlayer";
import { FirstRunVault } from "./FirstRunVault";
import { InlineStatusBar } from "./InlineStatusBar";
import {
  LazyCommandPalette,
  LazyCommitmentsHub,
  LazyCommitmentsTab,
  LazyConfirmDialog,
  LazyCopilotPanel,
  LazyEnhancedNotes,
  LazyMeetingBriefView,
  LazyMemoryPanel,
  LazyMoveMeetingDialog,
  LazyPermissionDialog,
  LazyRecipesTab,
  LazyRetranscribeDialog,
  LazySettingsDialog,
  LazySpacesDialog,
  RailFallback,
  TabPanelFallback,
} from "./lazy";
import { NotesEditor } from "./NotesEditor";
import { Sidebar } from "./Sidebar";
import { TopBar } from "./TopBar";
import { TranscriptRail } from "./TranscriptRail";

const TAB_ORDER: NotesTab[] = ["notes", "enhanced", "commitments", "recipes"];

export function AppShell() {
  const bootstrapped = useAppStore((s) => s.bootstrapped);
  const bootstrap = useAppStore((s) => s.bootstrap);
  const settings = useAppStore((s) => s.settings);
  const activeMeeting = useAppStore((s) => s.activeMeeting);
  const loadingMeetingDetail = useAppStore((s) => s.loadingMeetingDetail);
  const activeTab = useAppStore((s) => s.activeTab);
  const setActiveTab = useAppStore((s) => s.setActiveTab);
  const activeRail = useAppStore((s) => s.activeRail);
  const activeView = useAppStore((s) => s.activeView);
  const commandPaletteOpen = useAppStore((s) => s.commandPaletteOpen);
  const settingsOpen = useAppStore((s) => s.settingsOpen);
  const spacesDialogOpen = useAppStore((s) => s.spacesDialogOpen);
  const moveMeetingId = useAppStore((s) => s.moveMeetingId);
  const retranscribeMeetingId = useAppStore((s) => s.retranscribeMeetingId);
  const permissionDialog = useAppStore((s) => s.permissionDialog);
  const dismissPermissionDialog = useAppStore((s) => s.dismissPermissionDialog);
  const openPrivacySettings = useAppStore((s) => s.openPrivacySettings);
  const retryPermissions = useAppStore((s) => s.retryPermissions);
  const confirmDialog = useAppStore((s) => s.confirmDialog);
  const setConfirmDialog = useAppStore((s) => s.setConfirmDialog);
  const startRecording = useAppStore((s) => s.startRecording);
  const liveAnnouncement = useAppStore((s) => s.liveAnnouncement);

  const selectedEventId = useAgendaStore((s) => s.selectedEventId);
  const openCommitmentCount = useMemoryStore(
    (s) => s.meetingCommitments.filter((c) => c.status === "open").length,
  );

  const [draggingFiles, setDraggingFiles] = useState(false);
  const handleDragStateChange = useCallback((dragging: boolean) => {
    setDraggingFiles(dragging);
  }, []);

  useBackendEvents(handleDragStateChange);
  useAutosave();
  useMarkerShortcuts();

  useEffect(() => {
    const handleCommandPaletteKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && !e.altKey && e.key.toLowerCase() === "k") {
        e.preventDefault();
        const open = useAppStore.getState().commandPaletteOpen;
        useAppStore.getState().setCommandPaletteOpen(!open);
      }
    };
    window.addEventListener("keydown", handleCommandPaletteKey);
    return () => window.removeEventListener("keydown", handleCommandPaletteKey);
  }, []);

  useEffect(() => {
    void bootstrap();
  }, [bootstrap]);

  const needsVault = bootstrapped && settings !== null && !settings.vault_path;

  const handleTabKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    let next: NotesTab | undefined;
    if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
      const idx = TAB_ORDER.indexOf(activeTab);
      const delta = e.key === "ArrowRight" ? 1 : -1;
      next = TAB_ORDER[(idx + delta + TAB_ORDER.length) % TAB_ORDER.length];
    } else if (e.key === "Home") {
      next = TAB_ORDER[0];
    } else if (e.key === "End") {
      next = TAB_ORDER[TAB_ORDER.length - 1];
    }
    if (!next) return;
    e.preventDefault();
    setActiveTab(next);
    document.getElementById(`tab-${next}`)?.focus();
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
            ) : activeView === "commitments_hub" ? (
              <Suspense fallback={<TabPanelFallback />}>
                <LazyCommitmentsHub />
              </Suspense>
            ) : selectedEventId !== null ? (
              <Suspense fallback={<TabPanelFallback />}>
                <LazyMeetingBriefView />
              </Suspense>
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
                  className="flex h-9 shrink-0 items-center gap-3 overflow-x-auto border-b border-line pr-4 pl-6 lg:gap-4 lg:pl-17"
                >
                  <button
                    type="button"
                    role="tab"
                    id="tab-notes"
                    aria-selected={activeTab === "notes"}
                    aria-controls="panel-notes"
                    tabIndex={activeTab === "notes" ? 0 : -1}
                    onClick={() => setActiveTab("notes")}
                    className={`h-full shrink-0 whitespace-nowrap border-b-2 text-xs font-medium ${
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
                    className={`h-full shrink-0 whitespace-nowrap border-b-2 text-xs font-medium ${
                      activeTab === "enhanced"
                        ? "border-ink text-ink"
                        : "border-transparent text-muted hover:text-ink"
                    }`}
                  >
                    Enhanced notes
                  </button>
                  <button
                    type="button"
                    role="tab"
                    id="tab-commitments"
                    aria-selected={activeTab === "commitments"}
                    aria-controls="panel-commitments"
                    tabIndex={activeTab === "commitments" ? 0 : -1}
                    onClick={() => setActiveTab("commitments")}
                    className={`h-full shrink-0 whitespace-nowrap border-b-2 text-xs font-medium ${
                      activeTab === "commitments"
                        ? "border-ink text-ink"
                        : "border-transparent text-muted hover:text-ink"
                    }`}
                  >
                    Commitments{" "}
                    <span className="tabular-nums text-muted">({openCommitmentCount})</span>
                  </button>
                  <button
                    type="button"
                    role="tab"
                    id="tab-recipes"
                    aria-selected={activeTab === "recipes"}
                    aria-controls="panel-recipes"
                    tabIndex={activeTab === "recipes" ? 0 : -1}
                    onClick={() => setActiveTab("recipes")}
                    className={`h-full shrink-0 whitespace-nowrap border-b-2 text-xs font-medium ${
                      activeTab === "recipes"
                        ? "border-ink text-ink"
                        : "border-transparent text-muted hover:text-ink"
                    }`}
                  >
                    Recipes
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
                ) : activeTab === "enhanced" ? (
                  <div
                    role="tabpanel"
                    id="panel-enhanced"
                    aria-labelledby="tab-enhanced"
                    className="flex min-h-0 flex-1 flex-col"
                  >
                    <Suspense fallback={<TabPanelFallback />}>
                      <LazyEnhancedNotes />
                    </Suspense>
                  </div>
                ) : activeTab === "commitments" ? (
                  <div
                    role="tabpanel"
                    id="panel-commitments"
                    aria-labelledby="tab-commitments"
                    className="flex min-h-0 flex-1 flex-col"
                  >
                    <Suspense fallback={<TabPanelFallback />}>
                      <LazyCommitmentsTab />
                    </Suspense>
                  </div>
                ) : (
                  <div
                    role="tabpanel"
                    id="panel-recipes"
                    aria-labelledby="tab-recipes"
                    className="flex min-h-0 flex-1 flex-col"
                  >
                    <Suspense fallback={<TabPanelFallback />}>
                      <LazyRecipesTab />
                    </Suspense>
                  </div>
                )}
              </>
            )}
          </main>

          {activeView !== "commitments_hub" && !needsVault && activeRail === "memory" ? (
            <Suspense fallback={<RailFallback title="Memory" />}>
              <LazyMemoryPanel />
            </Suspense>
          ) : activeView !== "commitments_hub" && !needsVault && activeRail === "copilot" ? (
            <Suspense fallback={<RailFallback title="Co-Pilot" />}>
              <LazyCopilotPanel />
            </Suspense>
          ) : activeView !== "commitments_hub" &&
            !needsVault &&
            activeMeeting &&
            selectedEventId === null ? (
            <TranscriptRail />
          ) : null}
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

      {settingsOpen ? (
        <Suspense fallback={null}>
          <LazySettingsDialog />
        </Suspense>
      ) : null}

      {spacesDialogOpen ? (
        <Suspense fallback={null}>
          <LazySpacesDialog />
        </Suspense>
      ) : null}

      {moveMeetingId ? (
        <Suspense fallback={null}>
          {/* Keyed, so that each meeting starts from its own Space. */}
          <LazyMoveMeetingDialog key={moveMeetingId} />
        </Suspense>
      ) : null}

      {retranscribeMeetingId ? (
        <Suspense fallback={null}>
          <LazyRetranscribeDialog key={retranscribeMeetingId} />
        </Suspense>
      ) : null}

      {permissionDialog ? (
        <Suspense fallback={null}>
          <LazyPermissionDialog
            missing={permissionDialog.missing}
            message={permissionDialog.message}
            onOpenSettings={(pane) => void openPrivacySettings(pane)}
            onRetry={() => void retryPermissions()}
            onClose={dismissPermissionDialog}
          />
        </Suspense>
      ) : null}

      {confirmDialog ? (
        <Suspense fallback={null}>
          <LazyConfirmDialog
            title={confirmDialog.title}
            body={confirmDialog.body}
            confirmLabel={confirmDialog.confirmLabel}
            destructive={confirmDialog.destructive}
            onConfirm={confirmDialog.onConfirm}
            onCancel={() => setConfirmDialog(null)}
          />
        </Suspense>
      ) : null}

      {commandPaletteOpen ? (
        <Suspense fallback={null}>
          <LazyCommandPalette />
        </Suspense>
      ) : null}
    </div>
  );
}
