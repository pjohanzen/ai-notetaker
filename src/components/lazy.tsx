import { lazy } from "react";

export const LazySettingsDialog = lazy(() =>
  import("./SettingsDialog").then((m) => ({ default: m.SettingsDialog })),
);
export const LazySettingsGeneralTab = lazy(() =>
  import("./SettingsGeneralTab").then((m) => ({ default: m.SettingsGeneralTab })),
);
export const LazySettingsTranscriptionTab = lazy(() =>
  import("./SettingsTranscriptionTab").then((m) => ({ default: m.SettingsTranscriptionTab })),
);
export const LazySettingsAiTab = lazy(() =>
  import("./SettingsAiTab").then((m) => ({ default: m.SettingsAiTab })),
);
export const LazySettingsPeopleTab = lazy(() =>
  import("./SettingsPeopleTab").then((m) => ({ default: m.SettingsPeopleTab })),
);
export const LazySettingsIntegrationsTab = lazy(() =>
  import("./SettingsIntegrationsTab").then((m) => ({ default: m.SettingsIntegrationsTab })),
);
export const LazySettingsHealthTab = lazy(() =>
  import("./SettingsHealthTab").then((m) => ({ default: m.SettingsHealthTab })),
);

export const LazyEnhancedNotes = lazy(() =>
  import("./EnhancedNotes").then((m) => ({ default: m.EnhancedNotes })),
);
export const LazyCommitmentsTab = lazy(() =>
  import("./CommitmentsTab").then((m) => ({ default: m.CommitmentsTab })),
);
export const LazyRecipesTab = lazy(() =>
  import("./RecipesTab").then((m) => ({ default: m.RecipesTab })),
);
export const LazyMeetingBriefView = lazy(() =>
  import("./MeetingBriefView").then((m) => ({ default: m.MeetingBriefView })),
);

export const LazyMemoryPanel = lazy(() =>
  import("./MemoryPanel").then((m) => ({ default: m.MemoryPanel })),
);
export const LazyCopilotPanel = lazy(() =>
  import("./CopilotPanel").then((m) => ({ default: m.CopilotPanel })),
);

export const LazyPermissionDialog = lazy(() =>
  import("./PermissionDialog").then((m) => ({ default: m.PermissionDialog })),
);
export const LazyConfirmDialog = lazy(() =>
  import("./ConfirmDialog").then((m) => ({ default: m.ConfirmDialog })),
);

export const LazySpacesDialog = lazy(() =>
  import("./SpacesDialog").then((m) => ({ default: m.SpacesDialog })),
);
export const LazyCommandPalette = lazy(() =>
  import("./CommandPalette").then((m) => ({ default: m.CommandPalette })),
);
export const LazyCommitmentsHub = lazy(() =>
  import("./CommitmentsHub").then((m) => ({ default: m.CommitmentsHub })),
);
export const LazyMoveMeetingDialog = lazy(() =>
  import("./MoveMeetingDialog").then((m) => ({ default: m.MoveMeetingDialog })),
);
export const LazyRetranscribeDialog = lazy(() =>
  import("./RetranscribeDialog").then((m) => ({ default: m.RetranscribeDialog })),
);

export function RailFallback({ title }: { title: string }) {
  return (
    <aside
      aria-label={title}
      className="flex h-full w-64 shrink-0 flex-col border-l border-line bg-rail lg:w-80"
    >
      <div className="flex h-9 shrink-0 items-center justify-between border-b border-line px-3">
        <h2 className="text-xs font-medium text-muted">{title}</h2>
      </div>
    </aside>
  );
}

export function TabPanelFallback() {
  return <div className="flex min-h-0 flex-1" />;
}
