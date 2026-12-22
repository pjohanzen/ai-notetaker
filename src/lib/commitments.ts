import type { Commitment } from "../types/ipc";

/** Who and when come first, because the meeting's title is what can be cut short. */
export function commitmentDetails({ owner, due_hint, meeting_title }: Commitment): string {
  return [owner, due_hint && `Due: ${due_hint}`, meeting_title].filter(Boolean).join(" · ");
}
