import { useEffect, useMemo, useRef, useState } from "react";
import { formatAudioStatus, formatTimestamp } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { usePlayerStore } from "../stores/playerStore";
import { audioUrl } from "../types/ipc";

export function AudioPlayer() {
  const activeMeeting = useAppStore((s) => s.activeMeeting);
  const purgeAudio = useAppStore((s) => s.purgeAudio);
  const setConfirmDialog = useAppStore((s) => s.setConfirmDialog);
  const playRequest = usePlayerStore((s) => s.request);
  const clearRequest = usePlayerStore((s) => s.clearRequest);

  const audioRef = useRef<HTMLAudioElement>(null);
  const stopAtMsRef = useRef<number | null>(null);
  const lastHandledNonceRef = useRef<number>(0);

  const [playing, setPlaying] = useState(false);
  const [currentMs, setCurrentMs] = useState(0);
  const [durationMs, setDurationMs] = useState(0);
  const [playbackNotice, setPlaybackNotice] = useState<string | null>(null);

  const meetingId = activeMeeting?.id ?? null;
  const audioPath = activeMeeting?.audio_path ?? null;
  const status = activeMeeting?.status ?? null;
  const src = useMemo(() => (audioPath ? audioUrl(audioPath) : null), [audioPath]);

  useEffect(() => {
    stopAtMsRef.current = null;
    setPlaying(false);
    setCurrentMs(0);
    setDurationMs((activeMeeting?.duration_sec ?? 0) * 1000);
    setPlaybackNotice(null);
  }, [meetingId, audioPath, activeMeeting?.duration_sec]);

  useEffect(() => {
    if (!playRequest || playRequest.nonce === lastHandledNonceRef.current) return;
    if (playRequest.meetingId !== meetingId) return;

    lastHandledNonceRef.current = playRequest.nonce;

    if (status === "recording") {
      setPlaybackNotice("Audio cannot play until recording stops.");
      clearRequest();
      return;
    }

    if (!src) {
      setPlaybackNotice("Audio for this meeting has been deleted.");
      clearRequest();
      return;
    }

    const audio = audioRef.current;
    if (!audio) return;

    setPlaybackNotice(null);
    stopAtMsRef.current = playRequest.endMs;
    const targetSec = playRequest.seekMs / 1000;

    const performSeekAndPlay = () => {
      audio.currentTime = targetSec;
      setCurrentMs(playRequest.seekMs);
      const promise = audio.play();
      if (promise && typeof promise.catch === "function") {
        promise.catch(() => {
          setPlaybackNotice("Could not play audio for this meeting.");
        });
      }
    };

    if (audio.readyState >= 1) {
      performSeekAndPlay();
    } else {
      const onLoaded = () => {
        audio.removeEventListener("loadedmetadata", onLoaded);
        performSeekAndPlay();
      };
      audio.addEventListener("loadedmetadata", onLoaded);
      audio.load();
    }
  }, [playRequest, meetingId, src, status, clearRequest]);

  const togglePlay = () => {
    const audio = audioRef.current;
    if (!audio || !src) return;
    if (audio.paused) {
      stopAtMsRef.current = null;
      setPlaybackNotice(null);
      const p = audio.play();
      if (p && typeof p.catch === "function") {
        p.catch(() => setPlaybackNotice("Could not play audio for this meeting."));
      }
    } else {
      audio.pause();
    }
  };

  if (!activeMeeting) {
    return null;
  }

  const audioAvailable = Boolean(src) && status !== "recording";
  const statusLabel = formatAudioStatus(
    activeMeeting.status,
    activeMeeting.audio_path,
    activeMeeting.audio_expires_at,
  );
  const maxDurationMs = Math.max(durationMs, activeMeeting.duration_sec * 1000, 1);

  return (
    <footer
      aria-label="Audio player"
      className="flex h-11 shrink-0 items-center gap-3 border-t border-line bg-paper px-4 text-xs"
    >
      <audio
        ref={audioRef}
        src={audioAvailable ? src ?? undefined : undefined}
        preload="metadata"
        onPlay={() => setPlaying(true)}
        onPause={() => setPlaying(false)}
        onEnded={() => {
          setPlaying(false);
          stopAtMsRef.current = null;
        }}
        onLoadedMetadata={(e) => {
          const d = e.currentTarget.duration;
          if (Number.isFinite(d) && d > 0) {
            setDurationMs(Math.round(d * 1000));
          }
        }}
        onTimeUpdate={(e) => {
          const ms = Math.round(e.currentTarget.currentTime * 1000);
          setCurrentMs(ms);
          if (stopAtMsRef.current !== null && ms >= stopAtMsRef.current) {
            e.currentTarget.pause();
            stopAtMsRef.current = null;
          }
        }}
        onError={() => {
          if (audioAvailable) {
            setPlaybackNotice("Audio file could not be loaded.");
          }
        }}
      />

      {audioAvailable ? (
        <>
          <button
            type="button"
            onClick={togglePlay}
            aria-label={playing ? "Pause audio" : "Play audio"}
            className="w-12 shrink-0 rounded-control border border-line bg-raised px-2 py-1 text-center text-xs text-ink hover:bg-rail"
          >
            {playing ? "Pause" : "Play"}
          </button>

          <span className="w-11 shrink-0 text-right tabular-nums text-muted">
            {formatTimestamp(currentMs)}
          </span>

          <input
            type="range"
            aria-label="Playback position"
            min={0}
            max={maxDurationMs}
            value={Math.min(currentMs, maxDurationMs)}
            onChange={(e) => {
              const nextMs = Number(e.target.value);
              stopAtMsRef.current = null;
              setCurrentMs(nextMs);
              if (audioRef.current) {
                audioRef.current.currentTime = nextMs / 1000;
              }
            }}
            className="min-w-0 flex-1 accent-ink"
          />

          <span className="w-11 shrink-0 tabular-nums text-muted">
            {formatTimestamp(durationMs || activeMeeting.duration_sec * 1000)}
          </span>
        </>
      ) : (
        <span className="flex-1 text-muted">{playbackNotice ?? statusLabel}</span>
      )}

      {playbackNotice && audioAvailable ? (
        <span className="shrink-0 text-record" role="status">
          {playbackNotice}
        </span>
      ) : null}

      <div className="ml-auto flex shrink-0 items-center gap-2.5">
        {audioAvailable ? <span className="text-muted">{statusLabel}</span> : null}
        {activeMeeting.audio_path && activeMeeting.status !== "recording" ? (
          <button
            type="button"
            onClick={() =>
              setConfirmDialog({
                title: "Delete audio recording?",
                body: "This permanently deletes the local .m4a audio file for this meeting. Your notes and transcript stay intact, but audio playback and citations will no longer work.",
                confirmLabel: "Delete audio",
                onConfirm: () => purgeAudio(activeMeeting.id),
              })
            }
            className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-record hover:bg-rail"
          >
            Delete
          </button>
        ) : null}
      </div>
    </footer>
  );
}
