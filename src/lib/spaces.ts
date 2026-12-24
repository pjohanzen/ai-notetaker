/** `null` is every meeting, `""` the vault folder itself, a path that Space and the ones below it. */
export type SpaceFilter = string | null;

export function inSpace(space: string, filter: SpaceFilter): boolean {
  if (filter === null) return true;
  if (filter === "") return space === "";
  // "Clients" holds "Clients/Acme", never "Clients2".
  return space === filter || space.startsWith(`${filter}/`);
}

export function spaceLabel(space: string): string {
  return space === "" ? "General" : space;
}
