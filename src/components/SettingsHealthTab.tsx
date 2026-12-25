import { useEffect, useRef, useState, type ReactNode } from "react";
import { appleSpeechStatusLabel, localSttEngineLabel } from "../lib/appleSpeech";
import { formatAppError } from "../lib/errors";
import { formatMeetingDate } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import {
  api,
  type AppleSpeechStatus,
  type HealthReport,
  type LocalSttEngine,
  type ModelId,
  type PermissionState,
  type PrivacyMode,
  type PrivacyPane,
  type SecretId,
  type VoiceTypingHealth,
} from "../types/ipc";

type Tone = "ok" | "attention" | "unknown";

const PILL_LABELS: Record<Tone, string> = {
  ok: "OK",
  attention: "Needs attention",
  unknown: "Unknown",
};

const PILL_TONES: Record<Tone, string> = {
  ok: "border-line bg-rail text-ink",
  attention: "border-line bg-paper text-record",
  unknown: "border-line bg-paper text-muted",
};

const MODEL_NAMES: Record<ModelId, string> = {
  whisper_base: "Whisper Base",
  whisper_small: "Whisper Small",
  whisper_turbo: "Whisper Turbo",
  voice_embedding: "Voice embeddings",
};

const SECRET_LABELS: Record<SecretId, string> = {
  deepgram: "Deepgram",
  anthropic: "Anthropic",
  openai_compatible: "OpenAI-compatible",
  embeddings: "Embeddings",
};

const PRIVACY_LABELS: Record<PrivacyMode, string> = {
  cloud_fast: "Cloud Fast",
  local_only: "Local-Only Private",
};

export function StatusPill({ tone }: { tone: Tone }) {
  return (
    <span
      className={`shrink-0 rounded-control border px-1.5 py-0.5 text-xs ${PILL_TONES[tone]}`}
    >
      {PILL_LABELS[tone]}
    </span>
  );
}

function HealthRow({
  title,
  tone,
  children,
}: {
  title: string;
  tone: Tone;
  children: ReactNode;
}) {
  return (
    <li className="space-y-1 rounded-control border border-line bg-paper p-3">
      <div className="flex items-start justify-between gap-3">
        <p className="text-sm font-medium text-ink">{title}</p>
        <StatusPill tone={tone} />
      </div>
      <div className="space-y-0.5 text-xs text-muted">{children}</div>
    </li>
  );
}

function permissionTone(state: PermissionState): Tone {
  if (state === "granted") return "ok";
  if (state === "unknown") return "unknown";
  return "attention";
}

function permissionLabel(state: PermissionState): string {
  switch (state) {
    case "granted":
      return "Allowed";
    case "denied":
      return "Denied";
    case "not_determined":
      return "Not determined";
    case "unknown":
      return "Unknown";
  }
}

function PermissionRow({
  title,
  state,
  pane,
  onOpenSettings,
}: {
  title: string;
  state: PermissionState;
  pane: PrivacyPane;
  onOpenSettings: (pane: PrivacyPane) => void;
}) {
  const canOpen = state === "denied" || state === "not_determined";
  return (
    <HealthRow title={title} tone={permissionTone(state)}>
      <p>{permissionLabel(state)}</p>
      {canOpen ? (
        <button
          type="button"
          onClick={() => onOpenSettings(pane)}
          className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
        >
          Open System Settings
        </button>
      ) : null}
    </HealthRow>
  );
}

function vaultTone(report: HealthReport): Tone {
  if (!report.vault.configured) return "unknown";
  if (!report.vault.accessible || report.vault.watcher_state === "missing") return "attention";
  return "ok";
}

function inboxTone(report: HealthReport): Tone {
  if (!report.inbox.enabled) return "unknown";
  if (report.inbox.state === "folder_missing" || report.inbox.state === "waiting") {
    return "attention";
  }
  if (report.inbox.state === "off") return "unknown";
  return "ok";
}

function vaultWatcherLabel(state: HealthReport["vault"]["watcher_state"]): string {
  switch (state) {
    case "watching":
      return "Watching for changes";
    case "missing":
      return "Folder not found";
    case "unset":
      return "Not set";
  }
}

function inboxStateLabel(state: HealthReport["inbox"]["state"]): string {
  switch (state) {
    case "off":
      return "Off";
    case "watching":
      return "Watching";
    case "importing":
      return "Importing";
    case "waiting":
      return "Waiting";
    case "folder_missing":
      return "Folder not found";
  }
}

function mcpTone(report: HealthReport): Tone {
  return report.mcp.install_location_ok && !report.mcp.translocated && !report.mcp.warning
    ? "ok"
    : "attention";
}

function appleSpeechTone(status: AppleSpeechStatus): Tone {
  return status.availability === "ready" ? "ok" : "attention";
}

function engineTone(report: HealthReport): Tone {
  if (report.local_stt_engine === "apple_speech" && report.apple_speech.availability !== "ready") {
    return "attention";
  }
  return "ok";
}

function apiKeysTone(report: HealthReport): Tone {
  return Object.values(report.secrets_configured).some(Boolean) ? "ok" : "unknown";
}

function voiceTypingTone(voiceTyping: VoiceTypingHealth): Tone {
  switch (voiceTyping.status) {
    case "ready":
      return "ok";
    case "clipboard_fallback":
      return "attention";
    case "disabled":
      return "unknown";
  }
}

function voiceTypingModeLabel(mode: VoiceTypingHealth["mode"]): string {
  return mode === "hold" ? "Hold to dictate" : "Toggle";
}

export function SettingsHealthTab() {
  const openPrivacySettings = useAppStore((s) => s.openPrivacySettings);
  const announce = useAppStore((s) => s.announce);

  const [report, setReport] = useState<HealthReport | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [exporting, setExporting] = useState(false);
  const [exportedName, setExportedName] = useState<string | null>(null);
  const [exportError, setExportError] = useState<string | null>(null);
  const mounted = useRef(true);
  const loadSeq = useRef(0);
  const exportedStatusRef = useRef<HTMLParagraphElement | null>(null);
  const exportErrorRef = useRef<HTMLParagraphElement | null>(null);

  useEffect(() => {
    if (!exportedName) return;
    const line = exportedStatusRef.current;
    if (line && typeof line.scrollIntoView === "function") {
      line.scrollIntoView({ block: "nearest" });
    }
  }, [exportedName]);

  useEffect(() => {
    if (!exportError) return;
    const line = exportErrorRef.current;
    if (line && typeof line.scrollIntoView === "function") {
      line.scrollIntoView({ block: "nearest" });
    }
  }, [exportError]);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const load = async () => {
    const seq = ++loadSeq.current;
    setLoading(true);
    setError(null);
    try {
      const next = await api.getHealthReport();
      if (!next) throw new Error("The backend returned no report.");
      if (!mounted.current || seq !== loadSeq.current) return;
      setReport(next);
    } catch (loadError) {
      if (!mounted.current || seq !== loadSeq.current) return;
      setError(formatAppError(loadError, "Could not load health report").message);
    } finally {
      if (mounted.current && seq === loadSeq.current) setLoading(false);
    }
  };

  useEffect(() => {
    void load();
    // Runs once on open; Refresh calls the same function.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const handleExport = async () => {
    if (exporting) return;
    setExporting(true);
    setExportError(null);
    try {
      const name = await api.exportRedactedDiagnostics();
      if (!mounted.current) return;
      if (name !== null) {
        setExportedName(name);
        announce(`Saved ${name}`);
      }
    } catch (exportFailure) {
      if (!mounted.current) return;
      setExportError(formatAppError(exportFailure, "Could not export diagnostics").message);
    } finally {
      if (mounted.current) setExporting(false);
    }
  };

  if (report === null) {
    if (loading) {
      return (
        <p className="text-xs text-muted" role="status">
          Loading health report…
        </p>
      );
    }
    return (
      <div className="space-y-3 rounded-control border border-line bg-paper p-3">
        <p className="text-xs text-record" role="alert">
          {error ?? "Could not load health report."}
        </p>
        <button
          type="button"
          onClick={() => void load()}
          className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail"
        >
          Retry
        </button>
      </div>
    );
  }

  const vault = report.vault;
  const inbox = report.inbox;
  const mcp = report.mcp;
  const speech = report.apple_speech;
  const voiceTyping: VoiceTypingHealth = report.voice_typing ?? {
    enabled: false,
    accessibility_granted: false,
    status: "disabled",
    engine: report.local_stt_engine,
    hotkey: null,
    mode: "toggle",
  };

  return (
    <div className="space-y-5">
      <div className="flex items-center justify-between gap-2">
        <p className="text-xs text-muted">What this Mac has now.</p>
        <button
          type="button"
          disabled={loading}
          onClick={() => void load()}
          className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
        >
          {loading ? "Refreshing…" : "Refresh"}
        </button>
      </div>
      {error ? (
        <p className="text-xs text-record" role="alert">
          {error}
        </p>
      ) : null}

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Permissions</legend>
        <ul className="space-y-2">
          <PermissionRow
            title="Microphone"
            state={report.permissions.microphone}
            pane="microphone"
            onOpenSettings={(pane) => void openPrivacySettings(pane)}
          />
          <PermissionRow
            title="System audio"
            state={report.permissions.system_audio}
            pane="system_audio"
            onOpenSettings={(pane) => void openPrivacySettings(pane)}
          />
          <PermissionRow
            title="Calendar"
            state={report.permissions.calendars}
            pane="calendars"
            onOpenSettings={(pane) => void openPrivacySettings(pane)}
          />
        </ul>
      </fieldset>

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Audio</legend>
        <ul className="space-y-2">
          <HealthRow
            title="Audio devices"
            tone={
              report.audio_devices.default_input !== null &&
              report.audio_devices.default_output !== null
                ? "ok"
                : "attention"
            }
          >
            <p>Default input: {report.audio_devices.default_input ?? "None"}</p>
            <p>Default output: {report.audio_devices.default_output ?? "None"}</p>
          </HealthRow>
        </ul>
      </fieldset>

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Storage</legend>
        <ul className="space-y-2">
          <HealthRow title="Vault" tone={vaultTone(report)}>
            <p>{vault.configured ? "Vault folder is set." : "Vault folder is not set."}</p>
            <p>
              {vault.accessible
                ? "Vault folder is accessible."
                : "Vault folder is not accessible."}
            </p>
            <p>{vaultWatcherLabel(vault.watcher_state)}</p>
            <p>Path: {vault.redacted_path ?? "Not set"}</p>
          </HealthRow>
          <HealthRow title="Audio Inbox" tone={inboxTone(report)}>
            <p>{inbox.enabled ? "Audio Inbox is on." : "Audio Inbox is off."}</p>
            <p>{inboxStateLabel(inbox.state)}</p>
            <p>
              Waiting: {inbox.waiting} · Existing: {inbox.existing}
            </p>
            <p>Path: {inbox.redacted_path ?? "Not set"}</p>
          </HealthRow>
          <HealthRow title="MCP install location" tone={mcpTone(report)}>
            <p>Install location ok: {mcp.install_location_ok ? "yes" : "no"}</p>
            <p>Translocated: {mcp.translocated ? "yes" : "no"}</p>
            {mcp.translocated ? <p>Running from a translocated copy.</p> : null}
            {mcp.warning ? <p className="text-record">{mcp.warning}</p> : null}
            <p>Path: {mcp.redacted_binary_path ?? "Not available"}</p>
            <p>Local-Only meetings allowed: {mcp.allow_local_only ? "yes" : "no"}</p>
          </HealthRow>
          <HealthRow title="Database" tone={report.sqlite_integrity_ok ? "ok" : "attention"}>
            <p>Schema version: {report.db_schema_version}</p>
            <p>
              Integrity:{" "}
              {report.sqlite_integrity_summary ||
                (report.sqlite_integrity_ok ? "ok" : "failed")}
            </p>
          </HealthRow>
        </ul>
      </fieldset>

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Local speech and keys</legend>
        <ul className="space-y-2">
          <HealthRow title="Privacy mode" tone="ok">
            <p>{PRIVACY_LABELS[report.privacy_mode] ?? report.privacy_mode}</p>
          </HealthRow>
          <HealthRow title="Local engine" tone={engineTone(report)}>
            <p>{engineLabel(report.local_stt_engine)}</p>
          </HealthRow>
          <HealthRow title="Apple Speech" tone={appleSpeechTone(speech)}>
            <p>{appleSpeechStatusLabel(speech)}</p>
            <p>Installed locales: {speech.installed_locales}</p>
            <p>Language installed: {speech.locale_installed ? "yes" : "no"}</p>
          </HealthRow>
          <HealthRow title="Voice Typing" tone={voiceTypingTone(voiceTyping)}>
            {voiceTyping.status === "disabled" ? (
              <p>Disabled (opt-in in Settings → General).</p>
            ) : (
              <>
                <p>
                  {voiceTyping.status === "ready"
                    ? "Ready — auto-paste enabled with clipboard restore."
                    : "Clipboard fallback — Accessibility not granted."}
                </p>
                <p>
                  Engine: {localSttEngineLabel(voiceTyping.engine)} · Mode:{" "}
                  {voiceTypingModeLabel(voiceTyping.mode)}
                </p>
                {voiceTyping.status === "clipboard_fallback" ? (
                  <button
                    type="button"
                    onClick={() => void openPrivacySettings("accessibility")}
                    className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                  >
                    Open System Settings
                  </button>
                ) : null}
              </>
            )}
          </HealthRow>
          <HealthRow
            title="Installed models"
            tone={report.installed_models.length > 0 ? "ok" : "unknown"}
          >
            {report.installed_models.length === 0 ? (
              <p>None installed.</p>
            ) : (
              <ul className="space-y-0.5">
                {report.installed_models.map((id) => (
                  <li key={id} className="text-ink">
                    {MODEL_NAMES[id] ?? id}
                  </li>
                ))}
              </ul>
            )}
          </HealthRow>
          <HealthRow title="API keys" tone={apiKeysTone(report)}>
            {(Object.keys(SECRET_LABELS) as SecretId[]).map((id) => (
              <p key={id}>
                {SECRET_LABELS[id]}: {report.secrets_configured[id] ? "set" : "not set"}
              </p>
            ))}
          </HealthRow>
        </ul>
      </fieldset>

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">App</legend>
        <ul className="space-y-2">
          <HealthRow title="App and macOS" tone="ok">
            <p>App version: {report.app_version}</p>
            <p>macOS: {report.macos_version}</p>
            <p>Generated: {formatMeetingDate(report.generated_at)}</p>
          </HealthRow>
        </ul>
      </fieldset>

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Diagnostics</legend>
        <p className="text-xs text-muted">
          The export leaves out transcripts, notes, titles, names, API keys and home folder paths.
        </p>
        <div>
          <button
            type="button"
            disabled={exporting}
            onClick={() => void handleExport()}
            className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
          >
            {exporting ? "Exporting…" : "Export redacted diagnostics"}
          </button>
        </div>
        {exportedName ? (
          <p ref={exportedStatusRef} className="text-xs text-muted" role="status">
            Saved {exportedName}
          </p>
        ) : null}
        {exportError ? (
          <p ref={exportErrorRef} className="text-xs text-record" role="alert">
            {exportError}
          </p>
        ) : null}
      </fieldset>
    </div>
  );
}

function engineLabel(engine: LocalSttEngine | undefined): string {
  return engine === undefined ? "Whisper" : localSttEngineLabel(engine);
}
