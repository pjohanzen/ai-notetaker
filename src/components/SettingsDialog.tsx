import { open } from "@tauri-apps/plugin-dialog";
import { Suspense, useCallback, useEffect, useState } from "react";
import { formatAppError } from "../lib/errors";
import { useAgendaStore } from "../stores/agendaStore";
import { useAppStore, type SettingsTab } from "../stores/appStore";
import { useMemoryStore } from "../stores/memoryStore";
import { useModelStore } from "../stores/modelStore";
import type {
  AppleSpeechAvailability,
  AudioRetention,
  EmbeddingProviderKind,
  HotkeyPreset,
  LlmProviderKind,
  LocalSttEngine,
  ModelId,
  PrivacyMode,
  Settings,
  SttLanguage,
  VoiceStrictness,
  VoiceTypingHotkey,
  VoiceTypingMode,
} from "../types/ipc";
import type { InboxAfterImport } from "./SettingsGeneralTab";
import { Dialog } from "./Dialog";
import {
  LazySettingsAiTab,
  LazySettingsGeneralTab,
  LazySettingsHealthTab,
  LazySettingsIntegrationsTab,
  LazySettingsPeopleTab,
  LazySettingsTranscriptionTab,
} from "./lazy";

const DEFAULT_SETTINGS: Settings = {
  vault_path: null,
  stt_model: "nova-3",
  llm_provider: "anthropic",
  llm_base_url: null,
  llm_model: "",
  audio_retention: "days_14",
  privacy_mode: "cloud_fast",
  whisper_model: "whisper_base",
  embedding_provider: "none",
  embedding_base_url: null,
  embedding_model: "",
  mcp_allow_local_only: false,
  voice_strictness: "balanced",
  copilot_enabled: false,
  tray_enabled: true,
  keep_running_in_tray: false,
  meeting_detection_enabled: true,
  global_hotkey: null,
  stt_language: null,
  echo_suppression: false,
  disclosure_notice:
    "I'm using a local AI note taker for this call. Let me know if you'd prefer I turn it off.",
  inbox_enabled: false,
  inbox_path: null,
  inbox_space: "",
  inbox_local_only: false,
  inbox_after_import: "leave",
  local_stt_engine: "whisper",
  voice_memo_space: "",
  voice_typing_enabled: false,
  voice_typing_hotkey: null,
  voice_typing_mode: "toggle",
  voice_typing_engine: null,
};

const TABS: Array<{ id: SettingsTab; label: string }> = [
  { id: "general", label: "General" },
  { id: "transcription", label: "Transcription" },
  { id: "ai", label: "AI" },
  { id: "people", label: "People" },
  { id: "integrations", label: "Integrations" },
  { id: "health", label: "Health" },
];

export function SettingsDialog() {
  const settings = useAppStore((s) => s.settings);
  const secretsStatus = useAppStore((s) => s.secretsStatus);
  const saveSettings = useAppStore((s) => s.saveSettings);
  const setSecret = useAppStore((s) => s.setSecret);
  const setSettingsOpen = useAppStore((s) => s.setSettingsOpen);
  const activeTab = useAppStore((s) => s.settingsTab);
  const setActiveTab = useAppStore((s) => s.setSettingsTab);
  const loadKnownSpeakers = useAppStore((s) => s.loadKnownSpeakers);
  const loadModels = useModelStore((s) => s.loadModels);
  const loadMemoryStatus = useMemoryStore((s) => s.loadStatus);
  const refreshCalendar = useAgendaStore((s) => s.refreshCalendar);

  const initial = settings ?? DEFAULT_SETTINGS;
  const [vaultPath, setVaultPath] = useState<string | null>(initial.vault_path);
  const [audioRetention, setAudioRetention] = useState<AudioRetention>(initial.audio_retention);
  const [privacyMode, setPrivacyMode] = useState<PrivacyMode>(initial.privacy_mode);
  const [sttModel, setSttModel] = useState(initial.stt_model);
  const [whisperModel, setWhisperModel] = useState<Exclude<ModelId, "voice_embedding">>(
    initial.whisper_model,
  );
  const [llmProvider, setLlmProvider] = useState<LlmProviderKind>(initial.llm_provider);
  const [llmBaseUrl, setLlmBaseUrl] = useState(initial.llm_base_url ?? "");
  const [llmModel, setLlmModel] = useState(initial.llm_model);
  const [embeddingProvider, setEmbeddingProvider] = useState<EmbeddingProviderKind>(
    initial.embedding_provider,
  );
  const [embeddingBaseUrl, setEmbeddingBaseUrl] = useState(initial.embedding_base_url ?? "");
  const [embeddingModel, setEmbeddingModel] = useState(initial.embedding_model);
  const [mcpAllowLocalOnly, setMcpAllowLocalOnly] = useState(initial.mcp_allow_local_only);
  const [voiceStrictness, setVoiceStrictness] = useState<VoiceStrictness>(initial.voice_strictness);
  const [copilotEnabled, setCopilotEnabled] = useState(initial.copilot_enabled);
  const [trayEnabled, setTrayEnabled] = useState(initial.tray_enabled);
  const [keepRunningInTray, setKeepRunningInTray] = useState(initial.keep_running_in_tray);
  const [meetingDetectionEnabled, setMeetingDetectionEnabled] = useState(
    initial.meeting_detection_enabled,
  );
  const [globalHotkey, setGlobalHotkey] = useState<HotkeyPreset | null>(initial.global_hotkey);
  const [sttLanguage, setSttLanguage] = useState<SttLanguage | null>(initial.stt_language);
  const [echoSuppression, setEchoSuppression] = useState(initial.echo_suppression);
  const [disclosureNotice, setDisclosureNotice] = useState(initial.disclosure_notice);
  const [inboxEnabled, setInboxEnabled] = useState(initial.inbox_enabled);
  const [inboxPath, setInboxPath] = useState<string | null>(initial.inbox_path);
  const [inboxSpace, setInboxSpace] = useState(initial.inbox_space);
  const [inboxLocalOnly, setInboxLocalOnly] = useState(initial.inbox_local_only);
  const [inboxAfterImport, setInboxAfterImport] = useState<InboxAfterImport>(
    initial.inbox_after_import,
  );
  const [localSttEngine, setLocalSttEngine] = useState<LocalSttEngine>(
    initial.local_stt_engine ?? "whisper",
  );
  const [voiceMemoSpace, setVoiceMemoSpace] = useState(initial.voice_memo_space ?? "");
  const [voiceTypingEnabled, setVoiceTypingEnabled] = useState(
    initial.voice_typing_enabled ?? false,
  );
  const [voiceTypingHotkey, setVoiceTypingHotkey] = useState<VoiceTypingHotkey | null>(
    initial.voice_typing_hotkey ?? null,
  );
  const [voiceTypingMode, setVoiceTypingMode] = useState<VoiceTypingMode>(
    initial.voice_typing_mode ?? "toggle",
  );
  const [voiceTypingEngine, setVoiceTypingEngine] = useState<LocalSttEngine | null>(
    initial.voice_typing_engine ?? null,
  );
  const [appleSpeechAvailability, setAppleSpeechAvailability] =
    useState<AppleSpeechAvailability | null>(null);
  const [saving, setSaving] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);
  // Stable so the focus trap does not refocus the Close button on every render.
  const handleClose = useCallback(() => setSettingsOpen(false), [setSettingsOpen]);

  useEffect(() => {
    void loadModels();
    void loadMemoryStatus();
    void loadKnownSpeakers();
    void refreshCalendar();
  }, [loadModels, loadMemoryStatus, loadKnownSpeakers, refreshCalendar]);

  const handlePickVault = async () => {
    setLocalError(null);
    try {
      const selected = await open({
        title: "Choose notes vault folder",
        directory: true,
        multiple: false,
        canCreateDirectories: true,
      });
      if (typeof selected === "string" && selected.trim().length > 0) {
        setVaultPath(selected);
      }
    } catch (error) {
      setLocalError(formatAppError(error, "Could not open folder picker").message);
    }
  };

  const handlePickInbox = async () => {
    setLocalError(null);
    try {
      const selected = await open({
        title: "Choose the Audio Inbox folder",
        directory: true,
        multiple: false,
        canCreateDirectories: true,
      });
      if (typeof selected === "string" && selected.trim().length > 0) {
        setInboxPath(selected);
      }
    } catch (error) {
      setLocalError(formatAppError(error, "Could not open folder picker").message);
    }
  };

  const handleSaveSettings = async (e: React.FormEvent) => {
    e.preventDefault();
    setSaving(true);
    setLocalError(null);
    try {
      const trimmedBaseUrl = llmBaseUrl.trim();
      const trimmedEmbedBaseUrl = embeddingBaseUrl.trim();
      const engineToSave =
        localSttEngine === "apple_speech" && appleSpeechAvailability === "requires_macos26"
          ? "whisper"
          : localSttEngine;
      // Older fixtures omit the Phase 6 fields; keep their saved shape only while untouched.
      const voiceFieldsPresent =
        initial.voice_memo_space !== undefined ||
        initial.voice_typing_enabled !== undefined ||
        initial.voice_typing_hotkey !== undefined ||
        initial.voice_typing_mode !== undefined ||
        initial.voice_typing_engine !== undefined;
      const voiceFieldsChanged =
        voiceMemoSpace !== "" ||
        voiceTypingEnabled !== false ||
        voiceTypingHotkey !== null ||
        voiceTypingMode !== "toggle" ||
        voiceTypingEngine !== null;
      const includeVoiceFields = voiceFieldsPresent || voiceFieldsChanged;
      const ok = await saveSettings({
        ...initial,
        vault_path: vaultPath,
        stt_model: sttModel.trim() || "nova-3",
        llm_provider: llmProvider,
        llm_base_url: trimmedBaseUrl.length > 0 ? trimmedBaseUrl : null,
        llm_model: llmModel.trim(),
        audio_retention: audioRetention,
        privacy_mode: privacyMode,
        whisper_model: whisperModel,
        embedding_provider: embeddingProvider,
        embedding_base_url: trimmedEmbedBaseUrl.length > 0 ? trimmedEmbedBaseUrl : null,
        embedding_model: embeddingModel.trim(),
        mcp_allow_local_only: mcpAllowLocalOnly,
        voice_strictness: voiceStrictness,
        copilot_enabled: copilotEnabled,
        tray_enabled: trayEnabled,
        keep_running_in_tray: keepRunningInTray,
        meeting_detection_enabled: meetingDetectionEnabled,
        global_hotkey: globalHotkey,
        stt_language: sttLanguage,
        echo_suppression: echoSuppression,
        disclosure_notice: disclosureNotice.trim(),
        inbox_enabled: inboxEnabled && inboxPath !== null,
        inbox_path: inboxPath,
        inbox_space: inboxSpace,
        inbox_local_only: inboxLocalOnly,
        inbox_after_import: inboxAfterImport,
        ...(includeVoiceFields
          ? {
              voice_memo_space: voiceMemoSpace,
              voice_typing_enabled: voiceTypingEnabled,
              voice_typing_hotkey: voiceTypingHotkey,
              voice_typing_mode: voiceTypingMode,
              voice_typing_engine: voiceTypingEngine,
            }
          : {}),
        ...(engineToSave === "apple_speech" || initial.local_stt_engine !== undefined
          ? { local_stt_engine: engineToSave }
          : {}),
      });
      if (ok) {
        setSettingsOpen(false);
      } else {
        // The status bar shows it too, but this dialog covers it.
        setLocalError(useAppStore.getState().noticeError);
      }
    } finally {
      setSaving(false);
    }
  };

  const handleTabKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    let next: (typeof TABS)[number] | undefined;
    if (e.key === "ArrowRight") {
      const currentIndex = TABS.findIndex((t) => t.id === activeTab);
      next = TABS[(currentIndex + 1 + TABS.length) % TABS.length];
    } else if (e.key === "ArrowLeft") {
      const currentIndex = TABS.findIndex((t) => t.id === activeTab);
      next = TABS[(currentIndex - 1 + TABS.length) % TABS.length];
    } else if (e.key === "Home") {
      next = TABS[0];
    } else if (e.key === "End") {
      next = TABS[TABS.length - 1];
    } else {
      return;
    }
    e.preventDefault();
    if (!next) return;
    setActiveTab(next.id);
    document.getElementById(`settings-tab-${next.id}`)?.focus();
  };

  return (
    <Dialog
      title="Settings"
      description="Keys are stored in macOS Keychain and never shown again after saving."
      onClose={handleClose}
      wide
      footer={
        <div className="space-y-3">
          {localError ? (
            <p className="text-xs text-record" role="alert">
              {localError}
            </p>
          ) : null}
          <div className="flex justify-end gap-2">
            <button
              type="button"
              onClick={handleClose}
              className="rounded-control border border-line bg-paper px-3 py-1.5 text-sm text-ink hover:bg-rail"
            >
              Cancel
            </button>
            <button
              type="submit"
              form="settings-form"
              disabled={saving}
              className="rounded-control bg-ink px-3.5 py-1.5 text-sm font-medium text-paper hover:opacity-90 disabled:opacity-50"
            >
              {saving ? "Saving…" : "Save settings"}
            </button>
          </div>
        </div>
      }
    >
      <form id="settings-form" onSubmit={(e) => void handleSaveSettings(e)} className="space-y-4">
        <div
          role="tablist"
          aria-label="Settings sections"
          onKeyDown={handleTabKeyDown}
          className="flex h-9 items-center gap-4 border-b border-line"
        >
          {TABS.map((tab) => (
            <button
              key={tab.id}
              type="button"
              role="tab"
              id={`settings-tab-${tab.id}`}
              aria-selected={activeTab === tab.id}
              aria-controls={`settings-panel-${tab.id}`}
              tabIndex={activeTab === tab.id ? 0 : -1}
              onClick={() => setActiveTab(tab.id)}
              className={`h-full border-b-2 text-xs font-medium ${
                activeTab === tab.id
                  ? "border-ink text-ink"
                  : "border-transparent text-muted hover:text-ink"
              }`}
            >
              {tab.label}
            </button>
          ))}
        </div>

        <div
          role="tabpanel"
          id={`settings-panel-${activeTab}`}
          aria-labelledby={`settings-tab-${activeTab}`}
        >
          <Suspense fallback={<div className="min-h-40" />}>
            {activeTab === "general" ? (
              <LazySettingsGeneralTab
                vaultPath={vaultPath}
                audioRetention={audioRetention}
                copilotEnabled={copilotEnabled}
                trayEnabled={trayEnabled}
                keepRunningInTray={keepRunningInTray}
                meetingDetectionEnabled={meetingDetectionEnabled}
                globalHotkey={globalHotkey}
                disclosureNotice={disclosureNotice}
                inboxEnabled={inboxEnabled}
                inboxPath={inboxPath}
                inboxSpace={inboxSpace}
                inboxLocalOnly={inboxLocalOnly}
                inboxAfterImport={inboxAfterImport}
                voiceMemoSpace={voiceMemoSpace}
                voiceTypingEnabled={voiceTypingEnabled}
                voiceTypingHotkey={voiceTypingHotkey}
                voiceTypingMode={voiceTypingMode}
                voiceTypingEngine={voiceTypingEngine}
                onPickVault={() => void handlePickVault()}
                onPickInbox={() => void handlePickInbox()}
                onDisclosureNoticeChange={setDisclosureNotice}
                onInboxEnabledChange={setInboxEnabled}
                onInboxSpaceChange={setInboxSpace}
                onInboxLocalOnlyChange={setInboxLocalOnly}
                onInboxAfterImportChange={setInboxAfterImport}
                onVoiceMemoSpaceChange={setVoiceMemoSpace}
                onVoiceTypingEnabledChange={setVoiceTypingEnabled}
                onVoiceTypingHotkeyChange={setVoiceTypingHotkey}
                onVoiceTypingModeChange={setVoiceTypingMode}
                onVoiceTypingEngineChange={setVoiceTypingEngine}
                onAudioRetentionChange={setAudioRetention}
                onCopilotEnabledChange={setCopilotEnabled}
                onTrayEnabledChange={setTrayEnabled}
                onKeepRunningInTrayChange={setKeepRunningInTray}
                onMeetingDetectionEnabledChange={setMeetingDetectionEnabled}
                onGlobalHotkeyChange={setGlobalHotkey}
              />
            ) : activeTab === "transcription" ? (
              <LazySettingsTranscriptionTab
                privacyMode={privacyMode}
                sttModel={sttModel}
                whisperModel={whisperModel}
                secretsStatus={secretsStatus}
                sttLanguage={sttLanguage}
                echoSuppression={echoSuppression}
                localSttEngine={localSttEngine}
                onSttLanguageChange={setSttLanguage}
                onEchoSuppressionChange={setEchoSuppression}
                onPrivacyModeChange={setPrivacyMode}
                onSttModelChange={setSttModel}
                onWhisperModelChange={setWhisperModel}
                onLocalSttEngineChange={setLocalSttEngine}
                onAppleSpeechAvailabilityChange={setAppleSpeechAvailability}
                onSaveSecret={setSecret}
              />
            ) : activeTab === "ai" ? (
              <LazySettingsAiTab
                llmProvider={llmProvider}
                llmBaseUrl={llmBaseUrl}
                llmModel={llmModel}
                embeddingProvider={embeddingProvider}
                embeddingBaseUrl={embeddingBaseUrl}
                embeddingModel={embeddingModel}
                searchUnsaved={
                  embeddingProvider !== initial.embedding_provider ||
                  embeddingBaseUrl.trim() !== (initial.embedding_base_url ?? "") ||
                  embeddingModel.trim() !== initial.embedding_model
                }
                secretsStatus={secretsStatus}
                onLlmProviderChange={setLlmProvider}
                onLlmBaseUrlChange={setLlmBaseUrl}
                onLlmModelChange={setLlmModel}
                onEmbeddingProviderChange={setEmbeddingProvider}
                onEmbeddingBaseUrlChange={setEmbeddingBaseUrl}
                onEmbeddingModelChange={setEmbeddingModel}
                onSaveSecret={setSecret}
              />
            ) : activeTab === "people" ? (
              <LazySettingsPeopleTab
                voiceStrictness={voiceStrictness}
                onVoiceStrictnessChange={setVoiceStrictness}
              />
            ) : activeTab === "health" ? (
              <LazySettingsHealthTab />
            ) : (
              <LazySettingsIntegrationsTab
                mcpAllowLocalOnly={mcpAllowLocalOnly}
                onMcpAllowLocalOnlyChange={setMcpAllowLocalOnly}
              />
            )}
          </Suspense>
        </div>
      </form>
    </Dialog>
  );
}
