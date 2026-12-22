import { useEffect, useRef, useState } from "react";
import { useAppStore } from "../stores/appStore";
import type { SpeakerTarget } from "../types/ipc";

export function formatMeetingCount(count: number): string {
  return count === 1 ? "1 meeting" : `${count} meetings`;
}

interface SpeakerPickerProps {
  meetingId: string;
  label: string;
  onClose: () => void;
}

/** Names a voice: someone already known, or a new person. */
export function SpeakerPicker({ meetingId, label, onClose }: SpeakerPickerProps) {
  const knownSpeakers = useAppStore((s) => s.knownSpeakers);
  const assignSpeaker = useAppStore((s) => s.assignSpeaker);
  const [query, setQuery] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  const name = query.trim();
  const people = name
    ? knownSpeakers.filter((p) => p.name.toLowerCase().includes(name.toLowerCase()))
    : knownSpeakers;

  const choose = async (target: SpeakerTarget) => {
    if (await assignSpeaker(meetingId, label, target)) onClose();
  };

  return (
    <div
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          onClose();
        }
      }}
      className="mt-2 space-y-1.5 rounded-control border border-line bg-paper p-2"
    >
      <input
        ref={inputRef}
        type="text"
        aria-label={`Name ${label}`}
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder="Type a name…"
        className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
      />
      <ul className="max-h-36 space-y-0.5 overflow-y-auto">
        {people.map((person) => (
          <li key={person.id}>
            <button
              type="button"
              onClick={() => void choose({ kind: "existing", speaker_id: person.id })}
              className="flex w-full items-center justify-between gap-2 rounded-control px-2 py-1 text-left text-xs text-ink hover:bg-rail"
            >
              <span className="truncate font-medium">{person.name}</span>
              <span className="shrink-0 tabular-nums text-muted">
                {formatMeetingCount(person.meetings)}
              </span>
            </button>
          </li>
        ))}
        {name ? (
          <li>
            <button
              type="button"
              onClick={() => void choose({ kind: "new", name })}
              className="block w-full rounded-control px-2 py-1 text-left text-xs text-ink hover:bg-rail"
            >
              Add {name} as a new person
            </button>
          </li>
        ) : null}
      </ul>
      <div className="flex justify-end">
        <button
          type="button"
          onClick={onClose}
          className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
        >
          Cancel
        </button>
      </div>
    </div>
  );
}
