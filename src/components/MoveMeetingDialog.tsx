import { useState } from "react";
import { spaceLabel } from "../lib/spaces";
import { useAppStore } from "../stores/appStore";
import { useRecordingStore } from "../stores/recordingStore";
import { MOVE_WHILE_RECORDING, useSpacesStore } from "../stores/spacesStore";
import { Dialog } from "./Dialog";

const NEW_SPACE = "\u0000new";

export function MoveMeetingDialog() {
  const meetingId = useAppStore((s) => s.moveMeetingId);
  const meeting = useAppStore(
    (s) =>
      (s.activeMeeting?.id === meetingId ? s.activeMeeting : null) ??
      s.meetings.find((m) => m.id === meetingId) ??
      null,
  );
  const setMoveMeetingId = useAppStore((s) => s.setMoveMeetingId);
  const recording = useRecordingStore((s) => s.meetingId !== null && s.meetingId === meetingId);
  const spaces = useSpacesStore((s) => s.spaces);
  const move = useSpacesStore((s) => s.move);
  const create = useSpacesStore((s) => s.create);

  const [choice, setChoice] = useState<string>(meeting?.space ?? "");
  const [newPath, setNewPath] = useState("");
  const [moving, setMoving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (!meeting) return null;

  const close = () => setMoveMeetingId(null);
  const target = choice === NEW_SPACE ? newPath.trim() : choice;
  const choiceExists =
    choice === NEW_SPACE || choice === "" || spaces.some((s) => s.path === choice);
  const unchanged = choice !== NEW_SPACE && choice === meeting.space;
  const canMove =
    !moving &&
    !recording &&
    choiceExists &&
    !unchanged &&
    (choice !== NEW_SPACE || target !== "");

  const handleMove = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!canMove) return;
    setMoving(true);
    setError(null);
    let space = target;
    if (choice === NEW_SPACE) {
      // A path that is already a Space is simply that Space.
      const existing = spaces.find((s) => s.path.toLowerCase() === target.toLowerCase());
      if (existing) {
        space = existing.path;
      } else {
        const created = await create(target);
        if (!created) {
          setMoving(false);
          setError(useSpacesStore.getState().error);
          return;
        }
        space = created.path;
      }
    }
    const failure = await move(meeting.id, space);
    setMoving(false);
    if (failure) {
      setError(failure);
      return;
    }
    close();
  };

  const radioClass = "flex items-center gap-2 text-sm text-ink";

  return (
    <Dialog title="Move to another Space" description={meeting.title} onClose={close}>
      <form onSubmit={(e) => void handleMove(e)}>
        <fieldset className="space-y-1.5" disabled={moving}>
          <legend className="sr-only">Space</legend>
          <label className={radioClass}>
            <input
              type="radio"
              name="move-space"
              checked={choice === ""}
              onChange={() => setChoice("")}
            />
            <span>{spaceLabel("")}</span>
          </label>
          {spaces.map((space) => (
            <label key={space.path} className={radioClass}>
              <input
                type="radio"
                name="move-space"
                checked={choice === space.path}
                onChange={() => setChoice(space.path)}
              />
              <span className="min-w-0 truncate">{space.path}</span>
            </label>
          ))}
          <label className={radioClass}>
            <input
              type="radio"
              name="move-space"
              checked={choice === NEW_SPACE}
              onChange={() => setChoice(NEW_SPACE)}
            />
            <span>New Space</span>
          </label>
          <input
            type="text"
            aria-label="New Space path"
            value={newPath}
            onChange={(e) => {
              setNewPath(e.target.value);
              setChoice(NEW_SPACE);
            }}
            placeholder="Clients/Acme"
            className="ml-6 w-[calc(100%-1.5rem)] rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
          />
        </fieldset>

        {error ? (
          <p className="mt-3 text-xs text-record" role="alert">
            {error}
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
            disabled={!canMove}
            title={recording ? MOVE_WHILE_RECORDING : undefined}
            className="rounded-control bg-ink px-3.5 py-1.5 text-sm font-medium text-paper hover:opacity-90 disabled:opacity-50"
          >
            {moving ? "Moving…" : "Move"}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
