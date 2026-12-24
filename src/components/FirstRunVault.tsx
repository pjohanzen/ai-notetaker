import { open } from "@tauri-apps/plugin-dialog";
import { useState } from "react";
import { formatAppError } from "../lib/errors";
import { useAppStore } from "../stores/appStore";

export function FirstRunVault() {
  const settings = useAppStore((s) => s.settings);
  const saveSettings = useAppStore((s) => s.saveSettings);
  const [picking, setPicking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const handleChooseVault = async () => {
    setPicking(true);
    setError(null);
    try {
      const selected = await open({
        title: "Choose notes vault folder",
        directory: true,
        multiple: false,
        canCreateDirectories: true,
      });
      if (typeof selected !== "string" || selected.trim().length === 0) {
        return;
      }
      const baseSettings = settings ?? {
        vault_path: null,
        stt_model: "nova-3",
        llm_provider: "anthropic" as const,
        llm_base_url: null,
        llm_model: "",
        audio_retention: "days_14" as const,
        privacy_mode: "cloud_fast" as const,
        whisper_model: "whisper_base" as const,
        embedding_provider: "none" as const,
        embedding_base_url: null,
        embedding_model: "",
        mcp_allow_local_only: false,
        voice_strictness: "balanced" as const,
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
      };
      await saveSettings({ ...baseSettings, vault_path: selected });
    } catch (err) {
      setError(formatAppError(err, "Could not open folder picker").message);
    } finally {
      setPicking(false);
    }
  };

  return (
    <section
      className="flex flex-1 items-center justify-center p-8"
      aria-labelledby="vault-setup-title"
    >
      <div className="w-full max-w-md space-y-4">
        <h1 id="vault-setup-title" className="font-notes text-title text-ink">
          Choose a vault folder
        </h1>
        <p className="text-sm text-muted">
          Meetings are saved as plain Markdown files inside a folder you control. Pick where to
          store them to start taking notes.
        </p>
        {error ? (
          <p className="text-xs text-record" role="alert">
            {error}
          </p>
        ) : null}
        <div className="flex items-center gap-2 pt-1">
          <button
            type="button"
            disabled={picking}
            onClick={() => void handleChooseVault()}
            className="rounded-control bg-ink px-3.5 py-1.5 text-sm font-medium text-paper hover:opacity-90 disabled:opacity-50"
          >
            {picking ? "Opening…" : "Choose vault folder"}
          </button>
        </div>
      </div>
    </section>
  );
}
