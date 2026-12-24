import type { Meeting } from "../types/ipc";

export const AUDIO_EXTENSIONS = [
  "m4a",
  "mp3",
  "wav",
  "aac",
  "flac",
  "ogg",
  "webm",
  "mp4",
  "mov",
  "caf",
] as const;

export function isAudioFilePath(filePath: string): boolean {
  const clean = filePath.trim();
  const dot = clean.lastIndexOf(".");
  if (dot === -1 || dot === clean.length - 1) return false;
  const ext = clean.slice(dot + 1).toLowerCase();
  return (AUDIO_EXTENSIONS as readonly string[]).includes(ext);
}

export function isAudioAvailable(meeting: Pick<Meeting, "audio_path" | "audio_expires_at">): boolean {
  if (!meeting.audio_path) return false;
  if (!meeting.audio_expires_at) return true;
  const expiresMs = Date.parse(meeting.audio_expires_at);
  return Number.isNaN(expiresMs) || expiresMs > Date.now();
}
