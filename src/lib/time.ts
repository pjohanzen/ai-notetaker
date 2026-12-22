import { REPLAY_LEAD_IN_MS, type MeetingStatus } from "../types/ipc";

/**
 * Formats meeting time in milliseconds as `MM:SS` with uncapped minutes
 * (for example, 1h15m30s renders as `75:30`).
 */
export function formatTimestamp(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) {
    return "00:00";
  }
  const totalSeconds = Math.floor(ms / 1000);
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
}

export function formatDuration(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds <= 0) {
    return "00:00";
  }
  return formatTimestamp(seconds * 1000);
}

/** Computes replay start time with the contract lead-in, clamped at zero. */
export function seekStartMs(startMs: number): number {
  if (!Number.isFinite(startMs)) {
    return 0;
  }
  return Math.max(0, Math.floor(startMs) - REPLAY_LEAD_IN_MS);
}

export function formatMeetingDate(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) {
    return iso;
  }
  const now = new Date();
  const sameDay =
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate();

  if (sameDay) {
    return new Intl.DateTimeFormat(undefined, {
      hour: "numeric",
      minute: "2-digit",
    }).format(date);
  }

  const sameYear = date.getFullYear() === now.getFullYear();
  return new Intl.DateTimeFormat(
    undefined,
    sameYear
      ? { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }
      : { year: "numeric", month: "short", day: "numeric" },
  ).format(date);
}

/** "10:00 – 10:30 AM", with the date when it is not today. */
export function formatEventTime(startsAt: string, endsAt: string): string {
  const start = new Date(startsAt);
  const end = new Date(endsAt);
  if (Number.isNaN(start.getTime()) || Number.isNaN(end.getTime())) {
    return startsAt;
  }
  const today = start.toDateString() === new Date().toDateString();
  return new Intl.DateTimeFormat(undefined, {
    ...(today ? {} : { month: "short", day: "numeric" }),
    hour: "numeric",
    minute: "2-digit",
  }).formatRange(start, end);
}

export function formatAudioStatus(
  status: MeetingStatus,
  audioPath: string | null,
  audioExpiresAt: string | null,
  nowMs: number = Date.now(),
): string {
  if (status === "recording") {
    return "Audio is still recording";
  }
  if (!audioPath) {
    return "Audio deleted";
  }
  if (!audioExpiresAt) {
    return "Audio kept until notes are enhanced";
  }
  const expiresMs = new Date(audioExpiresAt).getTime();
  if (Number.isNaN(expiresMs)) {
    return "Audio available";
  }
  const diffMs = expiresMs - nowMs;
  if (diffMs <= 0) {
    return "Audio scheduled for deletion";
  }
  const days = Math.ceil(diffMs / (24 * 60 * 60 * 1000));
  if (days <= 1) {
    return "Audio deleted within 1 day";
  }
  return `Audio deleted in ${days} days`;
}
