import { useEffect, useState } from "react";
import { appleSpeechStatusLabel } from "../lib/appleSpeech";
import { formatAppError } from "../lib/errors";
import { useModelStore } from "../stores/modelStore";
import { useRecordingStore } from "../stores/recordingStore";
import {
  api,
  STT_LANGUAGE_LABELS,
  type AppleSpeechAvailability,
  type AppleSpeechStatus,
  type LocalSttEngine,
  type ModelId,
  type PrivacyMode,
  type SecretId,
  type SecretsStatus,
  type SttLanguage,
} from "../types/ipc";
import { GlossaryEditor } from "./GlossaryEditor";
import { LocalModelRow } from "./LocalModelRow";
import { SecretRow } from "./SecretRow";

const LANGUAGE_OPTIONS = Object.entries(STT_LANGUAGE_LABELS) as Array<[SttLanguage, string]>;

type WhisperModelId = Exclude<ModelId, "voice_embedding">;

interface SettingsTranscriptionTabProps {
  privacyMode: PrivacyMode;
  sttModel: string;
  whisperModel: WhisperModelId;
  secretsStatus: SecretsStatus | null;
  sttLanguage: SttLanguage | null;
  echoSuppression: boolean;
  localSttEngine: LocalSttEngine;
  onSttLanguageChange: (value: SttLanguage | null) => void;
  onEchoSuppressionChange: (value: boolean) => void;
  onPrivacyModeChange: (mode: PrivacyMode) => void;
  onSttModelChange: (value: string) => void;
  onWhisperModelChange: (id: WhisperModelId) => void;
  onLocalSttEngineChange: (value: LocalSttEngine) => void;
  onAppleSpeechAvailabilityChange?: (value: AppleSpeechAvailability | null) => void;
  onSaveSecret: (id: SecretId, value: string | null) => Promise<boolean>;
}

export function SettingsTranscriptionTab({
  privacyMode,
  sttModel,
  whisperModel,
  secretsStatus,
  sttLanguage,
  echoSuppression,
  localSttEngine,
  onSttLanguageChange,
  onEchoSuppressionChange,
  onPrivacyModeChange,
  onSttModelChange,
  onWhisperModelChange,
  onLocalSttEngineChange,
  onAppleSpeechAvailabilityChange,
  onSaveSecret,
}: SettingsTranscriptionTabProps) {
  const models = useModelStore((s) => s.models);
  const listError = useModelStore((s) => s.listError);
  const recording = useRecordingStore((s) => s.meetingId !== null);
  const progressById = useModelStore((s) => s.progressById);
  const errorsById = useModelStore((s) => s.errorsById);
  const downloadModel = useModelStore((s) => s.downloadModel);
  const cancelDownload = useModelStore((s) => s.cancelDownload);
  const deleteModel = useModelStore((s) => s.deleteModel);

  const whisperModels = models.filter((m) => m.id !== "voice_embedding");

  // Shown once Apple Speech is chosen, and kept while a macOS 26 block explains itself.
  const [showAppleSpeech, setShowAppleSpeech] = useState(localSttEngine === "apple_speech");
  const [appleStatus, setAppleStatus] = useState<AppleSpeechStatus | null>(null);
  const [appleLoading, setAppleLoading] = useState(false);
  const [appleInstalling, setAppleInstalling] = useState(false);
  const [appleError, setAppleError] = useState<string | null>(null);
  const showAppleStatus = localSttEngine === "apple_speech" || showAppleSpeech;

  useEffect(() => {
    if (!showAppleStatus) return;
    let cancelled = false;
    setAppleStatus(null);
    setAppleError(null);
    setAppleLoading(true);
    void Promise.resolve()
      .then(() => api.appleSpeechStatus(sttLanguage))
      .then((status) => {
        if (cancelled) return;
        setAppleStatus(status ?? null);
      })
      .catch((error) => {
        if (cancelled) return;
        setAppleError(formatAppError(error, "Could not check Apple Speech").message);
      })
      .finally(() => {
        if (!cancelled) setAppleLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [showAppleStatus, sttLanguage]);

  useEffect(() => {
    onAppleSpeechAvailabilityChange?.(appleStatus?.availability ?? null);
  }, [appleStatus, onAppleSpeechAvailabilityChange]);

  // macOS 26 is required: leave Whisper selected and keep the reason on screen.
  useEffect(() => {
    if (localSttEngine === "apple_speech" && appleStatus?.availability === "requires_macos26") {
      onLocalSttEngineChange("whisper");
    }
  }, [localSttEngine, appleStatus, onLocalSttEngineChange]);

  const handleInstallAppleSpeech = async () => {
    if (appleInstalling) return;
    setAppleInstalling(true);
    setAppleError(null);
    try {
      const installed = await api.installAppleSpeechAsset(sttLanguage);
      if (installed) {
        setAppleStatus(installed);
      } else {
        const refreshed = await api.appleSpeechStatus(sttLanguage);
        setAppleStatus(refreshed ?? null);
      }
    } catch (error) {
      setAppleError(formatAppError(error, "Could not download Apple Speech").message);
    } finally {
      setAppleInstalling(false);
    }
  };

  return (
    <div className="space-y-5">
      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Privacy mode</legend>
        <div className="space-y-2">
          <label className="flex items-start gap-2 text-sm text-ink">
            <input
              type="radio"
              name="privacy_mode"
              value="cloud_fast"
              disabled={recording}
              checked={privacyMode === "cloud_fast"}
              onChange={() => onPrivacyModeChange("cloud_fast")}
              className="mt-1"
            />
            <span>
              <span className="font-medium">Cloud Fast</span>
              <span className="block text-xs text-muted">
                Audio goes to Deepgram; fastest, separates speakers live.
              </span>
            </span>
          </label>
          <label className="flex items-start gap-2 text-sm text-ink">
            <input
              type="radio"
              name="privacy_mode"
              value="local_only"
              disabled={recording}
              checked={privacyMode === "local_only"}
              onChange={() => onPrivacyModeChange("local_only")}
              className="mt-1"
            />
            <span>
              <span className="font-medium">Local-Only Private</span>
              <span className="block text-xs text-muted">
                Nothing leaves this Mac unless you allow one request; words appear after each pause.
              </span>
            </span>
          </label>
        </div>
        <p className="text-xs text-muted">
          {recording
            ? "Stop the recording to change this."
            : "A meeting recorded in Local-Only stays on this Mac even after you switch back, unless you allow a request."}
        </p>
      </fieldset>

      <fieldset className="space-y-3 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Deepgram</legend>
        <SecretRow
          id="deepgram"
          label="Deepgram API key"
          saved={Boolean(secretsStatus?.deepgram)}
          helper={
            secretsStatus?.deepgram
              ? undefined
              : "Without a key, recording works but live transcription is off in Cloud Fast."
          }
          onSave={onSaveSecret}
        />
        <div className="space-y-1">
          <label htmlFor="stt-model" className="block text-xs font-medium text-ink">
            Deepgram model
          </label>
          <input
            id="stt-model"
            type="text"
            value={sttModel}
            onChange={(e) => onSttModelChange(e.target.value)}
            placeholder="nova-3"
            className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
          />
        </div>
      </fieldset>

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Language</legend>
        <div className="space-y-1">
          <label htmlFor="stt-language" className="block text-xs font-medium text-ink">
            Spoken language
          </label>
          <select
            id="stt-language"
            value={sttLanguage ?? ""}
            onChange={(e) =>
              onSttLanguageChange(e.target.value ? (e.target.value as SttLanguage) : null)
            }
            className="w-full rounded-control border border-line bg-paper px-2 py-1 text-sm text-ink"
          >
            <option value="">Detect automatically</option>
            {LANGUAGE_OPTIONS.map(([code, label]) => (
              <option key={code} value={code}>
                {label}
              </option>
            ))}
          </select>
        </div>
        <p className="text-xs text-muted">
          Used by Deepgram and by the local models. Choose one if detection picks the wrong
          language.
        </p>
      </fieldset>

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Calls without headphones</legend>
        <label className="flex items-center gap-2 text-sm text-ink">
          <input
            type="checkbox"
            checked={echoSuppression}
            onChange={(e) => onEchoSuppressionChange(e.target.checked)}
          />
          <span>Speaker-bleed suppression (no headphones)</span>
        </label>
        <p className="text-xs text-muted">
          Leaves out other people&apos;s voices that your microphone picks up from the speakers,
          so they are not transcribed as yours. The recording itself does not change.
        </p>
      </fieldset>

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Personal vocabulary</legend>
        <p className="text-xs text-muted">
          Names, products and jargon that transcription should get right. Sent with the audio or
          notes to the services you already use, never anywhere else. Saved at once.
        </p>
        <GlossaryEditor />
      </fieldset>

      <fieldset className="space-y-2 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Local engine</legend>
        <div className="space-y-2">
          <label className="flex items-center gap-2 text-sm text-ink">
            <input
              type="radio"
              name="local_stt_engine"
              value="whisper"
              checked={localSttEngine === "whisper"}
              onChange={() => {
                setShowAppleSpeech(false);
                onLocalSttEngineChange("whisper");
              }}
            />
            <span>Whisper</span>
          </label>
          <label className="flex items-center gap-2 text-sm text-ink">
            <input
              type="radio"
              name="local_stt_engine"
              value="apple_speech"
              disabled={appleStatus?.availability === "requires_macos26"}
              checked={localSttEngine === "apple_speech"}
              onChange={() => {
                setShowAppleSpeech(true);
                onLocalSttEngineChange("apple_speech");
              }}
            />
            <span>Apple Speech (on this Mac)</span>
          </label>
        </div>
        {showAppleStatus ? (
          <div className="ml-6 space-y-2 rounded-control border border-line bg-paper p-3">
            {appleLoading ? (
              <p className="text-xs text-muted" role="status">
                Checking Apple Speech…
              </p>
            ) : appleStatus ? (
              <div className="space-y-1.5">
                <div className="flex flex-wrap items-center gap-2">
                  <p className="text-xs text-ink" role="status">
                    {appleSpeechStatusLabel(appleStatus)}
                  </p>
                  {appleStatus.availability === "asset_required" ? (
                    <button
                      type="button"
                      disabled={appleInstalling}
                      onClick={() => void handleInstallAppleSpeech()}
                      className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
                    >
                      {appleInstalling ? "Downloading…" : "Download"}
                    </button>
                  ) : null}
                </div>
              </div>
            ) : null}
            {appleError ? (
              <p className="text-xs text-record" role="alert">
                {appleError}
              </p>
            ) : null}
          </div>
        ) : null}
        <p className="text-xs text-muted">
          Used in Local-Only mode. Whisper uses a downloaded model; Apple Speech uses this Mac&apos;s
          built-in speech model on macOS 26 or later.
        </p>
      </fieldset>

      <fieldset className="space-y-3 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Local Whisper models</legend>
        <p className="text-xs text-muted">
          Choose an installed model to transcribe on this Mac in Local-Only mode.
        </p>
        {whisperModels.length === 0 ? (
          listError ? (
            <p className="text-xs text-record" role="alert">
              {listError}
            </p>
          ) : null
        ) : (
          <ul className="space-y-2">
            {whisperModels.map((model) => (
              <LocalModelRow
                key={model.id}
                model={model}
                progress={progressById[model.id]}
                error={errorsById[model.id]}
                selectable
                selected={whisperModel === model.id}
                radioName="whisper_model"
                onSelect={(id) => {
                  if (id !== "voice_embedding") {
                    onWhisperModelChange(id);
                  }
                }}
                onDownload={(id) => void downloadModel(id)}
                onCancel={(id) => void cancelDownload(id)}
                onDelete={(id) => void deleteModel(id)}
              />
            ))}
          </ul>
        )}
      </fieldset>
    </div>
  );
}
