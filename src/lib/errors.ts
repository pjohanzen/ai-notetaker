import { isAppError, type AppErrorKind } from "../types/ipc";

export interface FormattedError {
  kind: AppErrorKind | "unknown";
  message: string;
}

export function formatAppError(error: unknown, fallbackContext: string): FormattedError {
  if (isAppError(error)) {
    return {
      kind: error.kind,
      message: humanizeAppError(error.kind, error.message, fallbackContext),
    };
  }
  if (error instanceof Error && error.message.trim().length > 0) {
    return {
      kind: "unknown",
      message: `${fallbackContext}. ${error.message}`,
    };
  }
  return {
    kind: "unknown",
    message: `${fallbackContext}. Try again.`,
  };
}

function humanizeAppError(kind: AppErrorKind, raw: string, context: string): string {
  const detail = raw.trim();
  switch (kind) {
    case "not_implemented":
      return detail || `${context} is not available yet in this build.`;
    case "vault_missing":
      return detail || "Vault folder is missing. Choose a vault folder in Settings.";
    case "missing_api_key":
      return detail || "API key is missing. Add it in Settings.";
    case "microphone_denied":
      return detail || "Microphone permission is off. Enable it in System Settings and try again.";
    case "system_audio_denied":
      return detail || "System audio permission is off. Enable it in System Settings and try again.";
    case "busy":
      return detail || `${context} could not start because another task is running. Wait for it to finish and try again.`;
    case "not_found":
      return detail || `${context} failed because the item was not found.`;
    case "invalid_input":
      return detail || `${context} failed because the input was not valid.`;
    case "storage":
      return detail || `${context} could not access local storage. Check folder permissions and try again.`;
    case "audio":
      return detail || `${context} ran into an audio problem. Check your audio devices and try again.`;
    case "transcription":
      return detail || "Transcription stopped. Check your Deepgram key and connection in Settings.";
    case "llm":
      return detail || "Could not enhance notes. Check your model settings and try again.";
    case "network":
      return detail || "Network request failed. Check your connection and try again.";
    case "keychain":
      return detail || "Could not access macOS Keychain. Try saving the key again.";
    case "cloud_blocked":
      return detail || "Local-Only mode is on, so nothing was sent.";
    case "model_missing":
      return detail || "This needs a local model. Download it in Settings.";
    case "calendar_denied":
      return detail || "Calendar access is off. Enable it in System Settings and try again.";
    case "local_model":
      return detail || "The local model stopped. Try again.";
    case "privacy_locked":
      return detail || "This meeting is Local-Only, so it never leaves this Mac.";
    case "conflict":
      return detail || "This meeting's notes were changed in another app.";
  }
}
