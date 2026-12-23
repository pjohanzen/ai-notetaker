import { useState } from "react";
import { useAppStore } from "../stores/appStore";
import { useModelStore } from "../stores/modelStore";
import type { Speaker, VoiceStrictness } from "../types/ipc";
import { LocalModelRow } from "./LocalModelRow";
import { formatMeetingCount } from "./SpeakerPicker";

const VOICE_STRICTNESS_OPTIONS: Array<{
  value: VoiceStrictness;
  label: string;
  description: string;
}> = [
  {
    value: "strict",
    label: "Strict",
    description: "Fewer automatic matches, with less chance of mixing up similar voices.",
  },
  {
    value: "balanced",
    label: "Balanced",
    description: "Default balance of automatic matches and accuracy.",
  },
  {
    value: "relaxed",
    label: "Relaxed",
    description: "More automatic matches, and similar voices may be mixed up.",
  },
];

interface SettingsPeopleTabProps {
  voiceStrictness: VoiceStrictness;
  onVoiceStrictnessChange: (value: VoiceStrictness) => void;
}

export function SettingsPeopleTab({
  voiceStrictness,
  onVoiceStrictnessChange,
}: SettingsPeopleTabProps) {
  const knownSpeakers = useAppStore((s) => s.knownSpeakers);
  const speakerError = useAppStore((s) => s.speakerError);
  const renameSpeaker = useAppStore((s) => s.renameSpeaker);
  const mergeSpeakers = useAppStore((s) => s.mergeSpeakers);
  const deleteSpeaker = useAppStore((s) => s.deleteSpeaker);
  const deleteVoiceprints = useAppStore((s) => s.deleteVoiceprints);
  const setConfirmDialog = useAppStore((s) => s.setConfirmDialog);

  const models = useModelStore((s) => s.models);
  const listError = useModelStore((s) => s.listError);
  const progressById = useModelStore((s) => s.progressById);
  const errorsById = useModelStore((s) => s.errorsById);
  const downloadModel = useModelStore((s) => s.downloadModel);
  const cancelDownload = useModelStore((s) => s.cancelDownload);
  const deleteModel = useModelStore((s) => s.deleteModel);

  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [mergingId, setMergingId] = useState<string | null>(null);
  const [mergeTargetId, setMergeTargetId] = useState("");

  const voiceModel = models.find((m) => m.id === "voice_embedding");

  const beginRename = (person: Speaker) => {
    setMergingId(null);
    setRenamingId(person.id);
    setRenameDraft(person.name);
  };

  const commitRename = async (id: string) => {
    const trimmed = renameDraft.trim();
    if (!trimmed) return;
    const ok = await renameSpeaker(id, trimmed);
    if (ok) {
      setRenamingId(null);
      setRenameDraft("");
    }
  };

  const beginMerge = (person: Speaker) => {
    const firstCandidate = knownSpeakers.find((s) => s.id !== person.id);
    setRenamingId(null);
    setMergingId(person.id);
    setMergeTargetId(firstCandidate?.id ?? "");
  };

  const confirmMerge = (from: Speaker) => {
    const target = knownSpeakers.find((s) => s.id === mergeTargetId && s.id !== from.id);
    if (!target) return;
    setConfirmDialog({
      title: `Merge "${from.name}" into "${target.name}"?`,
      body: `This moves all meeting appearances and voiceprints from ${from.name} (${formatMeetingCount(from.meetings)}) to ${target.name} (${formatMeetingCount(target.meetings)}) and deletes the duplicate entry. This cannot be undone.`,
      confirmLabel: "Merge people",
      destructive: true,
      onConfirm: async () => {
        const ok = await mergeSpeakers(from.id, target.id);
        if (ok) {
          setMergingId(null);
          setMergeTargetId("");
        }
      },
    });
  };

  return (
    <div className="space-y-5">
      <fieldset className="space-y-3 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Voice model</legend>
        <p className="text-xs text-muted">
          Voiceprints are stored only when you name a speaker, and they stay on this Mac.
        </p>
        {voiceModel ? (
          <ul className="space-y-2">
            <LocalModelRow
              model={voiceModel}
              progress={progressById[voiceModel.id]}
              error={errorsById[voiceModel.id]}
              onDownload={(id) => void downloadModel(id)}
              onCancel={(id) => void cancelDownload(id)}
              onDelete={(id) => void deleteModel(id)}
            />
          </ul>
        ) : (
          <p className="text-xs text-record" role="alert">
            {listError}
          </p>
        )}
      </fieldset>

      <fieldset className="space-y-3 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Voice matching</legend>
        <div className="space-y-2">
          {VOICE_STRICTNESS_OPTIONS.map((option) => (
            <label key={option.value} className="flex items-start gap-2 text-sm text-ink">
              <input
                type="radio"
                name="voice_strictness"
                value={option.value}
                checked={voiceStrictness === option.value}
                onChange={() => onVoiceStrictnessChange(option.value)}
                className="mt-1 shrink-0"
              />
              <span className="space-y-0.5">
                <span className="block font-medium text-ink">{option.label}</span>
                <span className="block text-xs text-muted">{option.description}</span>
              </span>
            </label>
          ))}
        </div>
        <p className="text-xs text-muted">Applies to the next recording.</p>
      </fieldset>

      <fieldset className="space-y-3 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">People</legend>
        {speakerError ? (
          <p className="text-xs text-record" role="alert">
            {speakerError}
          </p>
        ) : null}
        {knownSpeakers.length === 0 ? (
          <p className="text-xs text-muted">
            No people yet. Name a speaker in a meeting transcript to add them here.
          </p>
        ) : (
          <ul className="space-y-2">
            {knownSpeakers.map((person) => {
              const otherPeople = knownSpeakers.filter((s) => s.id !== person.id);
              const isRenaming = renamingId === person.id;
              const isMerging = mergingId === person.id;

              return (
                <li
                  key={person.id}
                  className="space-y-2 rounded-control border border-line bg-paper p-3"
                >
                  <div className="space-y-0.5">
                    {isRenaming ? (
                      <div className="flex items-center gap-2">
                        <label htmlFor={`rename-${person.id}`} className="sr-only">
                          Rename {person.name}
                        </label>
                        <input
                          id={`rename-${person.id}`}
                          type="text"
                          value={renameDraft}
                          autoFocus
                          onChange={(e) => setRenameDraft(e.target.value)}
                          onKeyDown={(e) => {
                            if (e.key === "Enter") {
                              e.preventDefault();
                              void commitRename(person.id);
                            } else if (e.key === "Escape") {
                              setRenamingId(null);
                            }
                          }}
                          className="min-w-0 flex-1 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink"
                        />
                        <button
                          type="button"
                          disabled={!renameDraft.trim()}
                          onClick={() => void commitRename(person.id)}
                          className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
                        >
                          Save
                        </button>
                        <button
                          type="button"
                          onClick={() => setRenamingId(null)}
                          className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                        >
                          Cancel
                        </button>
                      </div>
                    ) : (
                      <p className="truncate text-sm font-medium text-ink">{person.name}</p>
                    )}
                    <p className="text-xs tabular-nums text-muted">
                      {formatMeetingCount(person.meetings)} ·{" "}
                      {person.voiceprints > 0 ? "Voiceprint stored" : "No voiceprint"}
                    </p>
                  </div>

                  {!isRenaming ? (
                    <div className="flex flex-wrap items-center gap-1.5">
                      <button
                        type="button"
                        onClick={() => beginRename(person)}
                        className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                      >
                        Rename
                      </button>
                      {otherPeople.length > 0 ? (
                        <button
                          type="button"
                          onClick={() => beginMerge(person)}
                          className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                        >
                          Merge into…
                        </button>
                      ) : null}
                      {person.voiceprints > 0 ? (
                        <button
                          type="button"
                          onClick={() =>
                            setConfirmDialog({
                              title: `Delete voiceprint for "${person.name}"?`,
                              body: "This deletes the stored voiceprint from this Mac. The person stays named on past meetings, but future meetings will not match their voice automatically.",
                              confirmLabel: "Delete voiceprint",
                              destructive: true,
                              onConfirm: async () => {
                                await deleteVoiceprints(person.id);
                              },
                            })
                          }
                          className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-record hover:bg-rail"
                        >
                          Delete voiceprint
                        </button>
                      ) : null}
                      <button
                        type="button"
                        onClick={() =>
                          setConfirmDialog({
                            title: `Delete "${person.name}"?`,
                            body: "This removes this person and any stored voiceprint from this Mac. Their lines in past transcripts return to generic speaker labels.",
                            confirmLabel: "Delete person",
                            destructive: true,
                            onConfirm: async () => {
                              await deleteSpeaker(person.id);
                            },
                          })
                        }
                        className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-record hover:bg-rail"
                      >
                        Delete person
                      </button>
                    </div>
                  ) : null}

                  {isMerging ? (
                    <div className="flex items-center gap-2 pt-1">
                      <label htmlFor={`merge-${person.id}`} className="text-xs text-muted">
                        Merge into
                      </label>
                      <select
                        id={`merge-${person.id}`}
                        value={mergeTargetId}
                        onChange={(e) => setMergeTargetId(e.target.value)}
                        className="min-w-0 flex-1 rounded-control border border-line bg-paper px-2 py-1 text-xs text-ink"
                      >
                        {otherPeople.map((candidate) => (
                          <option key={candidate.id} value={candidate.id}>
                            {candidate.name} ({formatMeetingCount(candidate.meetings)})
                          </option>
                        ))}
                      </select>
                      <button
                        type="button"
                        disabled={!mergeTargetId}
                        onClick={() => confirmMerge(person)}
                        className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
                      >
                        Merge
                      </button>
                      <button
                        type="button"
                        onClick={() => setMergingId(null)}
                        className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                      >
                        Cancel
                      </button>
                    </div>
                  ) : null}
                </li>
              );
            })}
          </ul>
        )}
      </fieldset>
    </div>
  );
}
