import { open } from "@tauri-apps/plugin-dialog";
import { useState } from "react";
import { formatAppError } from "../lib/errors";
import { useAppStore } from "../stores/appStore";
import type { AudioRetention, LlmProviderKind, SecretId, Settings } from "../types/ipc";
import { Dialog } from "./Dialog";

interface SecretRowProps {
  label: string;
  id: SecretId;
  saved: boolean;
  helper?: string;
  onSave: (id: SecretId, value: string | null) => Promise<boolean>;
}

function SecretRow({ label, id, saved, helper, onSave }: SecretRowProps) {
  const [editing, setEditing] = useState(!saved);
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);

  const handleSave = async () => {
    const trimmed = draft.trim();
    if (!trimmed) return;
    setBusy(true);
    try {
      const ok = await onSave(id, trimmed);
      if (ok) {
        setDraft("");
        setEditing(false);
      }
    } finally {
      setBusy(false);
    }
  };

  const handleRemove = async () => {
    setBusy(true);
    try {
      const ok = await onSave(id, null);
      if (ok) {
        setDraft("");
        setEditing(true);
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-1.5">
      <div className="flex items-center justify-between gap-2">
        <label htmlFor={`secret-${id}`} className="text-xs font-medium text-ink">
          {label}
        </label>
        {saved && !editing ? (
          <div className="flex items-center gap-2 text-xs">
            <span className="text-muted">Saved</span>
            <button
              type="button"
              onClick={() => setEditing(true)}
              className="rounded-control border border-line bg-paper px-2 py-0.5 text-ink hover:bg-rail"
            >
              Replace
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => void handleRemove()}
              className="rounded-control border border-line bg-paper px-2 py-0.5 text-record hover:bg-rail disabled:opacity-50"
            >
              Remove
            </button>
          </div>
        ) : null}
      </div>

      {editing ? (
        <div className="flex gap-2">
          <input
            id={`secret-${id}`}
            type="password"
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            placeholder="Paste key"
            autoComplete="off"
            spellCheck={false}
            className="min-w-0 flex-1 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
          />
          <button
            type="button"
            disabled={busy || draft.trim().length === 0}
            onClick={() => void handleSave()}
            className="rounded-control bg-ink px-3 py-1 text-xs font-medium text-paper hover:opacity-90 disabled:opacity-40"
          >
            Save
          </button>
          {saved ? (
            <button
              type="button"
              onClick={() => {
                setDraft("");
                setEditing(false);
              }}
              className="rounded-control border border-line bg-paper px-2.5 py-1 text-xs text-muted hover:text-ink"
            >
              Cancel
            </button>
          ) : null}
        </div>
      ) : null}

      {helper ? <p className="text-xs text-muted">{helper}</p> : null}
    </div>
  );
}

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
};

const RETENTION_OPTIONS: Array<{ value: AudioRetention; label: string }> = [
  { value: "days_7", label: "7 days" },
  { value: "days_14", label: "14 days" },
  { value: "days_30", label: "30 days" },
  { value: "after_enhancement", label: "Delete right after enhancing" },
];

export function SettingsDialog() {
  const settings = useAppStore((s) => s.settings);
  const secretsStatus = useAppStore((s) => s.secretsStatus);
  const saveSettings = useAppStore((s) => s.saveSettings);
  const setSecret = useAppStore((s) => s.setSecret);
  const setSettingsOpen = useAppStore((s) => s.setSettingsOpen);

  const initial = settings ?? DEFAULT_SETTINGS;
  const [vaultPath, setVaultPath] = useState<string | null>(initial.vault_path);
  const [sttModel, setSttModel] = useState(initial.stt_model);
  const [llmProvider, setLlmProvider] = useState<LlmProviderKind>(initial.llm_provider);
  const [llmBaseUrl, setLlmBaseUrl] = useState(initial.llm_base_url ?? "");
  const [llmModel, setLlmModel] = useState(initial.llm_model);
  const [audioRetention, setAudioRetention] = useState<AudioRetention>(initial.audio_retention);
  const [saving, setSaving] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);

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

  const handleSaveSettings = async (e: React.FormEvent) => {
    e.preventDefault();
    setSaving(true);
    setLocalError(null);
    try {
      const trimmedBaseUrl = llmBaseUrl.trim();
      const ok = await saveSettings({
        ...initial,
        vault_path: vaultPath,
        stt_model: sttModel.trim() || "nova-3",
        llm_provider: llmProvider,
        llm_base_url: trimmedBaseUrl.length > 0 ? trimmedBaseUrl : null,
        llm_model: llmModel.trim(),
        audio_retention: audioRetention,
      });
      if (ok) {
        setSettingsOpen(false);
      }
    } finally {
      setSaving(false);
    }
  };

  const llmSecretId: SecretId | null =
    llmProvider === "anthropic"
      ? "anthropic"
      : llmProvider === "openai_compatible"
        ? "openai_compatible"
        : null;

  return (
    <Dialog
      title="Settings"
      description="Keys are stored in macOS Keychain and never shown again after saving."
      onClose={() => setSettingsOpen(false)}
      wide
    >
      <form onSubmit={(e) => void handleSaveSettings(e)} className="space-y-5">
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
              onClick={() => void handlePickVault()}
              className="shrink-0 rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail"
            >
              Choose folder
            </button>
          </div>
        </fieldset>

        <fieldset className="space-y-3 border-t border-line pt-4">
          <legend className="pr-2 text-sm font-medium text-ink">Transcription (Deepgram)</legend>
          <SecretRow
            id="deepgram"
            label="Deepgram API key"
            saved={Boolean(secretsStatus?.deepgram)}
            helper={
              secretsStatus?.deepgram
                ? undefined
                : "Without a key, recording works but live transcription is off."
            }
            onSave={setSecret}
          />
          <div className="space-y-1">
            <label htmlFor="stt-model" className="block text-xs font-medium text-ink">
              Deepgram model
            </label>
            <input
              id="stt-model"
              type="text"
              value={sttModel}
              onChange={(e) => setSttModel(e.target.value)}
              placeholder="nova-3"
              className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
            />
          </div>
        </fieldset>

        <fieldset className="space-y-3 border-t border-line pt-4">
          <legend className="pr-2 text-sm font-medium text-ink">Note enhancement (LLM)</legend>
          <div className="grid grid-cols-2 gap-3">
            <div className="space-y-1">
              <label htmlFor="llm-provider" className="block text-xs font-medium text-ink">
                Provider
              </label>
              <select
                id="llm-provider"
                value={llmProvider}
                onChange={(e) => setLlmProvider(e.target.value as LlmProviderKind)}
                className="w-full rounded-control border border-line bg-paper px-2 py-1 text-sm text-ink"
              >
                <option value="anthropic">Anthropic</option>
                <option value="openai_compatible">OpenAI-compatible</option>
                <option value="ollama">Ollama (local)</option>
              </select>
            </div>
            <div className="space-y-1">
              <label htmlFor="llm-model" className="block text-xs font-medium text-ink">
                Model
              </label>
              <input
                id="llm-model"
                type="text"
                value={llmModel}
                onChange={(e) => setLlmModel(e.target.value)}
                placeholder="Model name"
                className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
              />
            </div>
          </div>

          <div className="space-y-1">
            <label htmlFor="llm-base-url" className="block text-xs font-medium text-ink">
              Base URL (optional)
            </label>
            <input
              id="llm-base-url"
              type="url"
              value={llmBaseUrl}
              onChange={(e) => setLlmBaseUrl(e.target.value)}
              placeholder={
                llmProvider === "ollama"
                  ? "http://localhost:11434"
                  : "Leave blank to use provider default"
              }
              className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
            />
          </div>

          {llmSecretId ? (
            <SecretRow
              id={llmSecretId}
              label={
                llmProvider === "anthropic" ? "Anthropic API key" : "OpenAI-compatible API key"
              }
              saved={Boolean(secretsStatus?.[llmSecretId])}
              onSave={setSecret}
            />
          ) : (
            <p className="text-xs text-muted">Ollama runs locally and needs no API key.</p>
          )}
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
                  onChange={() => setAudioRetention(option.value)}
                />
                <span>{option.label}</span>
              </label>
            ))}
          </div>
          <p className="text-xs text-muted">
            Applies to new recordings. Existing recordings keep their current deletion date.
          </p>
        </fieldset>

        {localError ? (
          <p className="text-xs text-record" role="alert">
            {localError}
          </p>
        ) : null}

        <div className="flex justify-end gap-2 border-t border-line pt-4">
          <button
            type="button"
            onClick={() => setSettingsOpen(false)}
            className="rounded-control border border-line bg-paper px-3 py-1.5 text-sm text-ink hover:bg-rail"
          >
            Cancel
          </button>
          <button
            type="submit"
            disabled={saving}
            className="rounded-control bg-ink px-3.5 py-1.5 text-sm font-medium text-paper hover:opacity-90 disabled:opacity-50"
          >
            {saving ? "Saving…" : "Save settings"}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
