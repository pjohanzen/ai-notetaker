import type { AppleSpeechStatus, LocalSttEngine } from "../types/ipc";

/** Plain words for an Apple Speech status, as the backend reported it. */
export function appleSpeechStatusLabel(status: AppleSpeechStatus): string {
  switch (status.availability) {
    case "ready":
      return "Ready";
    case "asset_required": {
      const message = status.message?.trim();
      return message && message.length > 0
        ? message
        : "The Apple Speech model for this language needs to be downloaded.";
    }
    case "requires_macos26":
      return "Requires macOS 26 or later";
    case "unavailable": {
      const message = status.message?.trim();
      return message && message.length > 0 ? message : "Apple Speech is not available on this Mac.";
    }
    default:
      return status.message?.trim() || "Apple Speech is not available on this Mac.";
  }
}

export function localSttEngineLabel(engine: LocalSttEngine): string {
  return engine === "apple_speech" ? "Apple Speech (on this Mac)" : "Whisper";
}
