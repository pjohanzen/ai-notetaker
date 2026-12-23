import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore } from "../stores/appStore";
import {
  HOTKEY_PRESET_LABELS,
  type AudioRetention,
  type HotkeyPreset,
} from "../types/ipc";

const HOTKEY_OPTIONS = Object.entries(HOTKEY_PRESET_LABELS) as Array<[HotkeyPreset, string]>;

const RETENTION_OPTIONS: Array<{ value: AudioRetention; label: string }> = [
  { value: "days_7", label: "7 days" },
  { value: "days_14", label: "14 days" },
  { value: "days_30", label: "30 days" },
  { value: "after_enhancement", label: "Delete right after enhancing" },
];

interface SettingsGeneralTabProps {
  vaultPath: string | null;
  audioRetention: AudioRetention;
  copilotEnabled: boolean;
  trayEnabled: boolean;
  keepRunningInTray: boolean;
  meetingDetectionEnabled: boolean;
  globalHotkey: HotkeyPreset | null;
  onPickVault: () => void;
  onAudioRetentionChange: (value: AudioRetention) => void;
  onCopilotEnabledChange: (value: boolean) => void;
  onTrayEnabledChange: (value: boolean) => void;
  onKeepRunningInTrayChange: (value: boolean) => void;
  onMeetingDetectionEnabledChange: (value: boolean) => void;
  onGlobalHotkeyChange: (value: HotkeyPreset | null) => void;
}

export function SettingsGeneralTab({
  vaultPath,
  audioRetention,
  copilotEnabled,
  trayEnabled,
  keepRunningInTray,
  meetingDetectionEnabled,
  globalHotkey,
  onPickVault,
  onAudioRetentionChange,
  onCopilotEnabledChange,
  onTrayEnabledChange,
  onKeepRunningInTrayChange,
  onMeetingDetectionEnabledChange,
  onGlobalHotkeyChange,
}: SettingsGeneralTabProps) {
  const calendarPermission = useAgendaStore((s) => s.permission);
  const requestCalendarAccess = useAgendaStore((s) => s.requestAccess);
  const openPrivacySettings = useAppStore((s) => s.openPrivacySettings);

  return (
    <div className="space-y-5">
      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Notes vault</legend>
        <div className="flex items-center gap-2">
          <input
            type="text"
            readOnly
            aria-label="Vault folder path"
            value={vaultPath ?? "Not chosen"}
            className="min-w-0 flex-1 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-muted"
          />
          <button
            type="button"
            onClick={onPickVault}
            className="shrink-0 rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail"
          >
            Choose folder
          </button>
        </div>
      </fieldset>

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Audio retention</legend>
        <div className="space-y-1.5">
          {RETENTION_OPTIONS.map((option) => (
            <label key={option.value} className="flex items-center gap-2 text-sm text-ink">
              <input
                type="radio"
                name="audio_retention"
                value={option.value}
                checked={audioRetention === option.value}
                onChange={() => onAudioRetentionChange(option.value)}
              />
              <span>{option.label}</span>
            </label>
          ))}
        </div>
        <p className="text-xs text-muted">
          Applies to new recordings. Existing recordings keep their current deletion date.
        </p>
      </fieldset>

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Calendar access</legend>
        <p className="text-xs text-muted">
          {calendarPermission === "granted"
            ? "Calendar access is on. Upcoming meetings from the next 24 hours appear in the sidebar."
            : calendarPermission === "denied"
              ? "Calendar access is off. Enable it in System Settings to show upcoming meetings and briefs."
              : "Allow read-only access to Calendar.app to show upcoming meetings and pre-meeting briefs."}
        </p>
        <div>
          {calendarPermission === "denied" ? (
            <button
              type="button"
              onClick={() => void openPrivacySettings("calendars")}
              className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail"
            >
              Open Calendar settings
            </button>
          ) : calendarPermission !== "granted" ? (
            <button
              type="button"
              onClick={() => void requestCalendarAccess()}
              className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail"
            >
              Allow access
            </button>
          ) : null}
        </div>
      </fieldset>

      <fieldset className="space-y-3 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Co-Pilot</legend>
        <label className="flex items-center gap-2 text-sm text-ink">
          <input
            type="checkbox"
            checked={copilotEnabled}
            onChange={(e) => onCopilotEnabledChange(e.target.checked)}
          />
          <span>Live co-pilot</span>
        </label>
        <p className="text-xs text-muted">
          Watches the transcript on this Mac for agenda items and related past meetings. Nothing is
          sent anywhere.
        </p>
      </fieldset>

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Menu bar</legend>
        <label className="flex items-center gap-2 text-sm text-ink">
          <input
            type="checkbox"
            checked={trayEnabled}
            onChange={(e) => onTrayEnabledChange(e.target.checked)}
          />
          <span>Show in the menu bar</span>
        </label>
        <label className="flex items-center gap-2 text-sm text-ink">
          <input
            type="checkbox"
            checked={keepRunningInTray}
            disabled={!trayEnabled}
            onChange={(e) => onKeepRunningInTrayChange(e.target.checked)}
          />
          <span>Keep running in the menu bar when the window closes</span>
        </label>
        <p className="text-xs text-muted">
          {trayEnabled
            ? "Quit from the menu bar item to stop the app."
            : "Quit from the menu bar item to stop the app. Turn on Show in the menu bar to use this."}
        </p>
      </fieldset>

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Meeting detection</legend>
        <label className="flex items-center gap-2 text-sm text-ink">
          <input
            type="checkbox"
            checked={meetingDetectionEnabled}
            onChange={(e) => onMeetingDetectionEnabledChange(e.target.checked)}
          />
          <span>Suggest recording when a meeting starts</span>
        </label>
        <p className="text-xs text-muted">
          Notices when another app starts using the microphone. Never records by itself, and nothing
          is sent anywhere.
        </p>
        <div className="space-y-1">
          <label htmlFor="global-hotkey" className="block text-xs font-medium text-ink">
            Start or stop recording from anywhere
          </label>
          <select
            id="global-hotkey"
            value={globalHotkey ?? ""}
            onChange={(e) =>
              onGlobalHotkeyChange(e.target.value ? (e.target.value as HotkeyPreset) : null)
            }
            className="w-full rounded-control border border-line bg-paper px-2 py-1 text-sm text-ink"
          >
            <option value="">Off</option>
            {HOTKEY_OPTIONS.map(([preset, label]) => (
              <option key={preset} value={preset}>
                {label}
              </option>
            ))}
          </select>
        </div>
        <p className="text-xs text-muted">Works without Accessibility access.</p>
      </fieldset>
    </div>
  );
}
