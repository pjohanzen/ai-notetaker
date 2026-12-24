import type { SpaceFilter } from "../lib/spaces";
import type { Space } from "../types/ipc";

/** A Space's path can be any folder name, so the two other choices get values no path has. */
function encode(filter: SpaceFilter): string {
  if (filter === null) return "all";
  return filter === "" ? "general" : `space:${filter}`;
}

function decode(value: string): SpaceFilter {
  if (value === "all") return null;
  if (value === "general") return "";
  return value.slice("space:".length);
}

interface SpaceSelectProps {
  id: string;
  value: SpaceFilter;
  spaces: Space[];
  onChange: (filter: SpaceFilter) => void;
  /** Writes each Space's number of meetings after its path. */
  withCounts?: boolean;
}

export function SpaceSelect({ id, value, spaces, onChange, withCounts = false }: SpaceSelectProps) {
  // A Space that is gone from the list still shows until the list says so.
  const known = value === null || value === "" || spaces.some((s) => s.path === value);
  return (
    <select
      id={id}
      value={known ? encode(value) : "all"}
      onChange={(e) => onChange(decode(e.target.value))}
      className="w-full min-w-0 rounded-control border border-line bg-paper px-2 py-1 text-xs text-ink"
    >
      <option value="all">All meetings</option>
      <option value="general">General</option>
      {spaces.map((space) => (
        <option key={space.path} value={encode(space.path)}>
          {withCounts ? `${space.path} (${space.meetings})` : space.path}
        </option>
      ))}
    </select>
  );
}
