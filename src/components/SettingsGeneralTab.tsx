import { useEffect, useState } from "react";
import { formatAppError } from "../lib/errors";
import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore } from "../stores/appStore";
import { useInboxStore } from "../stores/inboxStore";
import { useSpacesStore } from "../stores/spacesStore";
import {
  api,
  DISCLOSURE_NOTICE_MAX_CHARS,
  HOTKEY_PRESET_LABELS,
  VOICE_TYPING_HOTKEY_LABELS,
  type AudioRetention,
  type HotkeyPreset,
  type InboxImport,
  type InboxStatus,
  type LocalSttEngine,
  type Settings,
  type VoiceTypingHealth,
  type VoiceTypingHotkey,
  type VoiceTypingMode,
} from "../types/ipc";

export type InboxAfterImport = Settings["inbox_after_import"];

const AFTER_IMPORT_OPTIONS: Array<{ value: InboxAfterImport; label: string }> = [
  { value: "leave", label: "Leave the file where it is" },
  { value: "move_to_imported", label: "Move it to an Imported folder beside it" },
];

const IMPORT_STATE_LABELS: Record<InboxImport["state"], string> = {
  importing: "Importing",
  imported: "Imported",
  failed: "Failed",
};

function files(count: number): string {
  return count === 1 ? "1 file" : `${count} files`;
}

function inboxSentence(status: InboxStatus): string | null {
  switch (status.state) {
    case "watching":
      return "Watching for new files.";
    case "importing":
      return "Importing…";
    case "waiting": {
      const waiting = `${files(status.waiting)} ${status.waiting === 1 ? "is" : "are"} waiting`;
      return status.message ? `${waiting}: ${status.message}` : `${waiting}.`;
    }
    case "folder_missing":
      return "The folder is not there right now. The app keeps looking for it.";
    case "off":
      return null;
  }
}

/** What the saved inbox is doing now. Shown only while the saved setting is on. */
function InboxLiveState() {
  const status = useInboxStore((s) => s.status);
  const error = useInboxStore((s) => s.error);
  const importingExisting = useInboxStore((s) => s.importingExisting);
  const load = useInboxStore((s) => s.load);
  const importExisting = useInboxStore((s) => s.importExisting);

  useEffect(() => {
    void load();
  }, [load]);

  if (!status) return null;
  const sentence = inboxSentence(status);

  return (
    <div className="space-y-2 rounded-control border border-line bg-paper p-3" role="status">
      {sentence ? <p className="text-xs text-ink">{sentence}</p> : null}
      {status.existing > 0 ? (
        <button
          type="button"
          disabled={importingExisting}
          onClick={() => void importExisting()}
          className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
        >
          Import {status.existing === 1 ? "1 existing file" : `${status.existing} existing files`}
        </button>
      ) : null}
      {status.recent.length > 0 ? (
        <ul className="space-y-1">
          {status.recent.map((item) => (
            <li key={`${item.file_name}-${item.created_at}`} className="text-xs">
              <div className="flex items-baseline justify-between gap-2">
                <span className="min-w-0 truncate text-ink">{item.file_name}</span>
                <span
                  className={`shrink-0 ${item.state === "failed" ? "text-record" : "text-muted"}`}
                >
                  {IMPORT_STATE_LABELS[item.state]}
                </span>
              </div>
              {item.error ? <p className="text-muted">{item.error}</p> : null}
            </li>
          ))}
        </ul>
      ) : null}
      {error ? (
        <p className="text-xs text-record" role="alert">
          {error}
        </p>
      ) : null}
    </div>
  );
}

const HOTKEY_OPTIONS = Object.entries(HOTKEY_PRESET_LABELS) as Array<[HotkeyPreset, string]>;

const VOICE_TYPING_HOTKEY_OPTIONS = Object.entries(VOICE_TYPING_HOTKEY_LABELS) as Array<
  [VoiceTypingHotkey, string]
>;

const VOICE_TYPING_MODES: Array<{ value: VoiceTypingMode; label: string }> = [
  { value: "toggle", label: "Toggle" },
  { value: "hold", label: "Hold to dictate" },
];

const VOICE_TYPING_ENGINES: Array<{ value: "" | LocalSttEngine; label: string }> = [
  { value: "", label: "Follow Local-Only engine" },
  { value: "whisper", label: "Whisper (whisper.cpp)" },
  { value: "apple_speech", label: "Apple Speech (macOS 26+)" },
];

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
  disclosureNotice: string;
  inboxEnabled: boolean;
  inboxPath: string | null;
  inboxSpace: string;
  inboxLocalOnly: boolean;
  inboxAfterImport: InboxAfterImport;
  voiceMemoSpace: string;
  voiceTypingEnabled: boolean;
  voiceTypingHotkey: VoiceTypingHotkey | null;
  voiceTypingMode: VoiceTypingMode;
  voiceTypingEngine: LocalSttEngine | null;
  onPickVault: () => void;
  onPickInbox: () => void;
  onDisclosureNoticeChange: (value: string) => void;
  onInboxEnabledChange: (value: boolean) => void;
  onInboxSpaceChange: (value: string) => void;
  onInboxLocalOnlyChange: (value: boolean) => void;
  onInboxAfterImportChange: (value: InboxAfterImport) => void;
  onVoiceMemoSpaceChange: (value: string) => void;
  onVoiceTypingEnabledChange: (value: boolean) => void;
  onVoiceTypingHotkeyChange: (value: VoiceTypingHotkey | null) => void;
  onVoiceTypingModeChange: (value: VoiceTypingMode) => void;
  onVoiceTypingEngineChange: (value: LocalSttEngine | null) => void;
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
  disclosureNotice,
  inboxEnabled,
  inboxPath,
  inboxSpace,
  inboxLocalOnly,
  inboxAfterImport,
  voiceMemoSpace,
  voiceTypingEnabled,
  voiceTypingHotkey,
  voiceTypingMode,
  voiceTypingEngine,
  onPickVault,
  onPickInbox,
  onDisclosureNoticeChange,
  onInboxEnabledChange,
  onInboxSpaceChange,
  onInboxLocalOnlyChange,
  onInboxAfterImportChange,
  onVoiceMemoSpaceChange,
  onVoiceTypingEnabledChange,
  onVoiceTypingHotkeyChange,
  onVoiceTypingModeChange,
  onVoiceTypingEngineChange,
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
  const announce = useAppStore((s) => s.announce);
  const inboxSaved = useAppStore((s) => s.settings?.inbox_enabled === true);
  const spaces = useSpacesStore((s) => s.spaces);
  // A Space that is gone stays on offer, so the saved choice is never changed by looking.
  const spaceKnown = inboxSpace === "" || spaces.some((s) => s.path === inboxSpace);
  const voiceMemoSpaceKnown =
    voiceMemoSpace === "" || spaces.some((s) => s.path === voiceMemoSpace);

  const [voiceStatus, setVoiceStatus] = useState<VoiceTypingHealth | null>(null);
  const [voiceStatusLoading, setVoiceStatusLoading] = useState(false);
  const [voiceStatusError, setVoiceStatusError] = useState<string | null>(null);
  const [grantingAccessibility, setGrantingAccessibility] = useState(false);

  // Read-only status check, only after the person opts in. Never prompts.
  useEffect(() => {
    if (!voiceTypingEnabled) {
      setVoiceStatus(null);
      setVoiceStatusError(null);
      setVoiceStatusLoading(false);
      return;
    }
    let cancelled = false;
    setVoiceStatusLoading(true);
    setVoiceStatusError(null);
    void Promise.resolve()
      .then(() => api.voiceTypingStatus())
      .then((status) => {
        if (cancelled) return;
        setVoiceStatus(status ?? null);
      })
      .catch((error) => {
        if (cancelled) return;
        setVoiceStatusError(
          formatAppError(error, "Could not check Accessibility access").message,
        );
      })
      .finally(() => {
        if (!cancelled) setVoiceStatusLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [voiceTypingEnabled]);

  const handleGrantAccessibility = async () => {
    if (grantingAccessibility) return;
    setGrantingAccessibility(true);
    setVoiceStatusError(null);
    try {
      const requested = await api.requestAccessibilityPermission();
      const refreshed = await api.voiceTypingStatus();
      if (refreshed) setVoiceStatus(refreshed);
      const granted = refreshed?.accessibility_granted ?? Boolean(requested);
      announce(granted ? "Accessibility granted" : "Accessibility not granted yet");
    } catch (error) {
      setVoiceStatusError(
        formatAppError(error, "Could not request Accessibility access").message,
      );
    } finally {
      setGrantingAccessibility(false);
    }
  };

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

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Disclosure notice</legend>
        <div className="space-y-1">
          <label htmlFor="disclosure-notice" className="block text-xs font-medium text-ink">
            Text to copy into a call&apos;s chat
          </label>
          <textarea
            id="disclosure-notice"
            rows={3}
            maxLength={DISCLOSURE_NOTICE_MAX_CHARS}
            value={disclosureNotice}
            onChange={(e) => onDisclosureNoticeChange(e.target.value)}
            className="w-full resize-y rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
          />
        </div>
        <p className="text-xs text-muted">Leave it empty to go back to the standard text.</p>
      </fieldset>

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Audio Inbox</legend>
        <div className="flex items-center gap-2">
          <input
            type="text"
            readOnly
            aria-label="Audio Inbox folder"
            value={inboxPath ?? "Not chosen"}
            className="min-w-0 flex-1 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-muted"
          />
          <button
            type="button"
            aria-label="Choose folder for the Audio Inbox"
            onClick={onPickInbox}
            className="shrink-0 rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail"
          >
            Choose folder
          </button>
        </div>
        <label className="flex items-center gap-2 text-sm text-ink">
          <input
            type="checkbox"
            checked={inboxEnabled}
            disabled={!inboxPath}
            onChange={(e) => onInboxEnabledChange(e.target.checked)}
          />
          <span>Import new audio files from this folder</span>
        </label>
        <div className="space-y-1">
          <label htmlFor="inbox-space" className="block text-xs font-medium text-ink">
            Put them in
          </label>
          <select
            id="inbox-space"
            value={inboxSpace === "" ? "general" : `space:${inboxSpace}`}
            onChange={(e) =>
              onInboxSpaceChange(
                e.target.value === "general" ? "" : e.target.value.slice("space:".length),
              )
            }
            className="w-full rounded-control border border-line bg-paper px-2 py-1 text-sm text-ink"
          >
            <option value="general">General</option>
            {!spaceKnown ? <option value={`space:${inboxSpace}`}>{inboxSpace}</option> : null}
            {spaces.map((space) => (
              <option key={space.path} value={`space:${space.path}`}>
                {space.path}
              </option>
            ))}
          </select>
        </div>
        <label className="flex items-center gap-2 text-sm text-ink">
          <input
            type="checkbox"
            checked={inboxLocalOnly}
            onChange={(e) => onInboxLocalOnlyChange(e.target.checked)}
          />
          <span>Make these meetings Local-Only</span>
        </label>
        <p className="text-xs text-muted">Transcribed on this Mac only. Needs a local model.</p>
        <div className="space-y-1.5" role="radiogroup" aria-label="After importing">
          <p className="text-xs font-medium text-ink">After importing</p>
          {AFTER_IMPORT_OPTIONS.map((option) => (
            <label key={option.value} className="flex items-center gap-2 text-sm text-ink">
              <input
                type="radio"
                name="inbox_after_import"
                value={option.value}
                checked={inboxAfterImport === option.value}
                onChange={() => onInboxAfterImportChange(option.value)}
              />
              <span>{option.label}</span>
            </label>
          ))}
        </div>
        <p className="text-xs text-muted">For Voice Memos and other recordings. Files are never deleted.</p>
        {inboxSaved ? <InboxLiveState /> : null}
      </fieldset>

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Quick Voice Memo</legend>
        <div className="space-y-1">
          <label htmlFor="voice-memo-space" className="block text-xs font-medium text-ink">
            Quick Voice Memo Space
          </label>
          <select
            id="voice-memo-space"
            value={voiceMemoSpace === "" ? "general" : `space:${voiceMemoSpace}`}
            onChange={(e) =>
              onVoiceMemoSpaceChange(
                e.target.value === "general" ? "" : e.target.value.slice("space:".length),
              )
            }
            className="w-full rounded-control border border-line bg-paper px-2 py-1 text-sm text-ink"
          >
            <option value="general">Vault folder</option>
            {!voiceMemoSpaceKnown ? (
              <option value={`space:${voiceMemoSpace}`}>{voiceMemoSpace}</option>
            ) : null}
            {spaces.map((space) => (
              <option key={space.path} value={`space:${space.path}`}>
                {space.path}
              </option>
            ))}
          </select>
        </div>
        <p className="text-xs text-muted">
          Quick Voice Memos capture the microphone only — no System Audio permission needed — and
          are filed into this Space.
        </p>
      </fieldset>

      <fieldset className="space-y-3 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Voice Typing (Local Dictation)</legend>
        <label className="flex items-center gap-2 text-sm text-ink">
          <input
            type="checkbox"
            checked={voiceTypingEnabled}
            onChange={(e) => onVoiceTypingEnabledChange(e.target.checked)}
          />
          <span>Enable local Voice Typing</span>
        </label>
        <p className="text-xs text-muted">
          Off by default: no background overhead and no Accessibility prompt until you turn it on.
          Dictation always runs on-device, never in the cloud.
        </p>
        {voiceTypingEnabled ? (
          <div className="space-y-3">
            <div className="space-y-1">
              <label
                htmlFor="voice-typing-hotkey"
                className="block text-xs font-medium text-ink"
              >
                Dictation shortcut
              </label>
              <select
                id="voice-typing-hotkey"
                value={voiceTypingHotkey ?? ""}
                onChange={(e) =>
                  onVoiceTypingHotkeyChange(
                    e.target.value ? (e.target.value as VoiceTypingHotkey) : null,
                  )
                }
                className="w-full rounded-control border border-line bg-paper px-2 py-1 text-sm text-ink"
              >
                <option value="">None</option>
                {VOICE_TYPING_HOTKEY_OPTIONS.map(([preset, label]) => (
                  <option key={preset} value={preset}>
                    {label}
                  </option>
                ))}
              </select>
            </div>
            <div className="space-y-1.5" role="radiogroup" aria-label="Trigger mode">
              <p className="text-xs font-medium text-ink">Trigger mode</p>
              {VOICE_TYPING_MODES.map((option) => (
                <label key={option.value} className="flex items-center gap-2 text-sm text-ink">
                  <input
                    type="radio"
                    name="voice_typing_mode"
                    value={option.value}
                    checked={voiceTypingMode === option.value}
                    onChange={() => onVoiceTypingModeChange(option.value)}
                  />
                  <span>{option.label}</span>
                </label>
              ))}
            </div>
            <div className="space-y-1">
              <label
                htmlFor="voice-typing-engine"
                className="block text-xs font-medium text-ink"
              >
                Local dictation engine
              </label>
              <select
                id="voice-typing-engine"
                value={voiceTypingEngine ?? ""}
                onChange={(e) =>
                  onVoiceTypingEngineChange(
                    e.target.value ? (e.target.value as LocalSttEngine) : null,
                  )
                }
                className="w-full rounded-control border border-line bg-paper px-2 py-1 text-sm text-ink"
              >
                {VOICE_TYPING_ENGINES.map((option) => (
                  <option key={option.value || "follow"} value={option.value}>
                    {option.label}
                  </option>
                ))}
              </select>
            </div>
            <div
              className="space-y-2 rounded-control border border-line bg-paper p-3"
              role="status"
            >
              <p className="text-xs font-medium text-ink">Accessibility</p>
              {voiceStatusLoading && voiceStatus === null ? (
                <p className="text-xs text-muted">Checking Accessibility access…</p>
              ) : voiceStatus ? (
                voiceStatus.accessibility_granted ? (
                  <p className="text-xs text-ink">
                    Accessibility granted — dictated text pastes directly and restores your
                    clipboard.
                  </p>
                ) : (
                  <div className="space-y-2">
                    <p className="text-xs text-ink">
                      Accessibility not granted — dictated text copies to your clipboard (press
                      Cmd+V).
                    </p>
                    <div className="flex flex-wrap gap-2">
                      <button
                        type="button"
                        disabled={grantingAccessibility}
                        onClick={() => void handleGrantAccessibility()}
                        className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
                      >
                        {grantingAccessibility ? "Requesting…" : "Grant Accessibility"}
                      </button>
                      <button
                        type="button"
                        onClick={() => void openPrivacySettings("accessibility")}
                        className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail"
                      >
                        Open Accessibility Settings
                      </button>
                    </div>
                  </div>
                )
              ) : null}
              {voiceStatusError ? (
                <p className="text-xs text-record" role="alert">
                  {voiceStatusError}
                </p>
              ) : null}
            </div>
          </div>
        ) : null}
      </fieldset>
    </div>
  );
}
