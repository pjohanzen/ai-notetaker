import { useEffect, useState } from "react";
import { appleSpeechStatusLabel } from "../lib/appleSpeech";
import { isAudioAvailable } from "../lib/audio";
import { formatAppError } from "../lib/errors";
import { useAppStore } from "../stores/appStore";
import { useModelStore } from "../stores/modelStore";
import {
  api,
  STT_LANGUAGE_LABELS,
  type AppleSpeechStatus,
  type ModelId,
  type RetranscribeOptions,
  type SttLanguage,
} from "../types/ipc";
import { Dialog } from "./Dialog";

type WhisperModelId = Exclude<ModelId, "voice_embedding">;

const LANGUAGE_OPTIONS = Object.entries(STT_LANGUAGE_LABELS) as Array<[SttLanguage, string]>;
const FIELD_CLASS =
  "w-full rounded-control border border-line bg-paper px-2 py-1 text-sm text-ink disabled:opacity-50";
const SMALL_BUTTON =
  "rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail";

export function RetranscribeDialog() {
  const meetingId = useAppStore((s) => s.retranscribeMeetingId);
  const meeting = useAppStore(
    (s) =>
      (s.activeMeeting?.id === meetingId ? s.activeMeeting : null) ??
      s.meetings.find((m) => m.id === meetingId) ??
      null,
  );
  const settings = useAppStore((s) => s.settings);
  const secretsStatus = useAppStore((s) => s.secretsStatus);
  const retranscribingMeetingId = useAppStore((s) => s.retranscribingMeetingId);
  const setRetranscribeMeetingId = useAppStore((s) => s.setRetranscribeMeetingId);
  const retranscribe = useAppStore((s) => s.retranscribe);
  const openSettings = useAppStore((s) => s.openSettings);
  const models = useModelStore((s) => s.models);

  const installedWhisper = models.filter(
    (m) => m.id !== "voice_embedding" && m.status.state === "installed",
  );
  const noLocalModels = installedWhisper.length === 0;

  const deepgramDisabledReason = meeting?.local_only
    ? "This meeting is Local-Only, so its audio never leaves this Mac."
    : settings?.privacy_mode === "local_only"
      ? "Turn off Local-Only mode to use Deepgram."
      : !secretsStatus?.deepgram
        ? "Add a Deepgram key in Settings first."
        : null;
  const deepgramDisabled = deepgramDisabledReason !== null;

  const defaultEngine: "local" | "cloud" = !deepgramDisabled ? "cloud" : "local";
  const defaultLocalModel =
    (settings &&
      installedWhisper.some((m) => m.id === settings.whisper_model) &&
      settings.whisper_model) ||
    ((installedWhisper[0]?.id as WhisperModelId | undefined) ?? "whisper_base");

  const [engine, setEngine] = useState<"local" | "cloud" | "apple_speech">(defaultEngine);
  const [localModel, setLocalModel] = useState<WhisperModelId>(defaultLocalModel);
  const [cloudModel, setCloudModel] = useState<string>(settings?.stt_model ?? "");
  const [language, setLanguage] = useState<SttLanguage | null>(settings?.stt_language ?? null);
  const [appleStatus, setAppleStatus] = useState<AppleSpeechStatus | null>(null);
  const [appleError, setAppleError] = useState<string | null>(null);
  const [appleLoading, setAppleLoading] = useState(true);

  useEffect(() => {
    let cancelled = false;
    setAppleLoading(true);
    setAppleStatus(null);
    setAppleError(null);
    void Promise.resolve()
      .then(() => api.appleSpeechStatus(language))
      .then((status) => {
        if (cancelled) return;
        setAppleStatus(status ?? null);
        setAppleLoading(false);
      })
      .catch((error) => {
        if (cancelled) return;
        setAppleError(formatAppError(error, "Could not check Apple Speech").message);
        setAppleLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [language]);

  if (!meeting) return null;

  const appleReady = appleStatus?.availability === "ready";
  const appleStatusText = appleLoading
    ? "Checking Apple Speech…"
    : appleError ??
      (appleStatus ? appleSpeechStatusLabel(appleStatus) : "Apple Speech is not available on this Mac.");

  const close = () => setRetranscribeMeetingId(null);

  const effectiveEngine =
    engine === "apple_speech" && !appleReady
      ? "local"
      : engine === "cloud" && deepgramDisabled
        ? "local"
        : engine === "local" && noLocalModels
          ? "cloud"
          : engine;

  const audioAvailable = isAudioAvailable(meeting);
  const canSubmit =
    audioAvailable &&
    retranscribingMeetingId === null &&
    (effectiveEngine === "apple_speech"
      ? appleReady
      : effectiveEngine === "local"
        ? !noLocalModels && installedWhisper.some((m) => m.id === localModel)
        : !deepgramDisabled && cloudModel.trim().length > 0);

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (!canSubmit) return;
    const options: RetranscribeOptions =
      effectiveEngine === "apple_speech"
        ? { engine: { kind: "apple_speech" }, language }
        : effectiveEngine === "local"
          ? { engine: { kind: "local", model: localModel }, language }
          : { engine: { kind: "cloud", model: cloudModel.trim() }, language };
    close();
    void retranscribe(meeting.id, options);
  };

  return (
    <Dialog
      title="Transcribe again"
      description="Replaces the transcript and the names given to speakers. Your notes, enhanced notes and commitments stay."
      onClose={close}
    >
      <form onSubmit={handleSubmit} className="space-y-4">
        <fieldset className="space-y-3">
          <legend className="sr-only">Transcription engine</legend>

          <div className="space-y-1.5">
            <label className="flex items-center gap-2 text-sm text-ink">
              <input
                type="radio"
                name="retranscribe-engine"
                value="local"
                disabled={noLocalModels}
                checked={!noLocalModels && effectiveEngine === "local"}
                onChange={() => setEngine("local")}
              />
              <span>On this Mac</span>
            </label>
            {noLocalModels ? (
              <div className="ml-6 flex flex-wrap items-center gap-2 text-xs text-muted">
                <span>Download a local model in Settings first.</span>
                <button
                  type="button"
                  onClick={() => {
                    close();
                    openSettings("transcription");
                  }}
                  className={SMALL_BUTTON}
                >
                  Open Settings
                </button>
              </div>
            ) : (
              <div className="ml-6">
                <label htmlFor="retranscribe-local-model" className="sr-only">
                  Local model
                </label>
                <select
                  id="retranscribe-local-model"
                  value={localModel}
                  disabled={effectiveEngine !== "local"}
                  onChange={(e) => setLocalModel(e.target.value as WhisperModelId)}
                  className={FIELD_CLASS}
                >
                  {installedWhisper.map((m) => (
                    <option key={m.id} value={m.id}>
                      {m.name}
                    </option>
                  ))}
                </select>
              </div>
            )}
          </div>

          <div className="space-y-1.5">
            <label className="flex items-center gap-2 text-sm text-ink">
              <input
                type="radio"
                name="retranscribe-engine"
                value="apple_speech"
                disabled={!appleReady}
                checked={appleReady && effectiveEngine === "apple_speech"}
                onChange={() => setEngine("apple_speech")}
              />
              <span>Apple Speech (on this Mac)</span>
            </label>
            <p className="ml-6 text-xs text-muted">
              {appleReady ? "Ready" : appleStatusText}
            </p>
          </div>

          <div className="space-y-1.5">
            <label className="flex items-center gap-2 text-sm text-ink">
              <input
                type="radio"
                name="retranscribe-engine"
                value="cloud"
                disabled={deepgramDisabled}
                checked={!deepgramDisabled && effectiveEngine === "cloud"}
                onChange={() => setEngine("cloud")}
              />
              <span>Deepgram</span>
            </label>
            <div className="ml-6 space-y-1">
              <label htmlFor="retranscribe-cloud-model" className="sr-only">
                Deepgram model
              </label>
              <input
                id="retranscribe-cloud-model"
                type="text"
                value={cloudModel}
                disabled={deepgramDisabled || effectiveEngine !== "cloud"}
                onChange={(e) => setCloudModel(e.target.value)}
                placeholder="nova-3"
                className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted disabled:opacity-50"
              />
              {deepgramDisabledReason ? (
                <p className="text-xs text-muted">{deepgramDisabledReason}</p>
              ) : null}
            </div>
          </div>
        </fieldset>

        <div className="space-y-1">
          <label htmlFor="retranscribe-language" className="block text-xs font-medium text-ink">
            Language
          </label>
          <select
            id="retranscribe-language"
            value={language ?? ""}
            onChange={(e) => setLanguage(e.target.value ? (e.target.value as SttLanguage) : null)}
            className={FIELD_CLASS}
          >
            <option value="">Detect automatically</option>
            {LANGUAGE_OPTIONS.map(([code, label]) => (
              <option key={code} value={code}>
                {label}
              </option>
            ))}
          </select>
        </div>

        {!audioAvailable ? (
          <p className="text-xs text-record" role="alert">
            Audio is no longer available for this meeting.
          </p>
        ) : null}

        <div className="mt-5 flex justify-end gap-2">
          <button
            type="button"
            onClick={close}
            className="rounded-control border border-line bg-paper px-3 py-1.5 text-sm text-ink hover:bg-rail"
          >
            Cancel
          </button>
          <button
            type="submit"
            disabled={!canSubmit}
            className="rounded-control bg-ink px-3.5 py-1.5 text-sm font-medium text-paper hover:opacity-90 disabled:opacity-50"
          >
            Transcribe again
          </button>
        </div>
      </form>
    </Dialog>
  );
}
