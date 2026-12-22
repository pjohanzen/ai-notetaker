import { describe, expect, it } from "vitest";
import type { TranscriptSegment } from "../types/ipc";
import { mergeTranscriptSegment } from "./transcriptStore";

function seg(overrides: Partial<TranscriptSegment>): TranscriptSegment {
  return {
    id: "s1",
    meeting_id: "m1",
    track: "others",
    speaker_label: "Speaker 1",
    start_ms: 1_000,
    end_ms: 2_000,
    text: "Hello",
    is_final: true,
    ...overrides,
  };
}

describe("mergeTranscriptSegment", () => {
  it("replaces interim text in place for the same track", () => {
    const initial = [
      seg({ id: "f1", start_ms: 1_000, end_ms: 2_000, text: "First final", is_final: true }),
      seg({ id: "interim-others", start_ms: 3_000, end_ms: 3_500, text: "Hel", is_final: false }),
    ];

    const updated = mergeTranscriptSegment(
      initial,
      seg({ id: "interim-others", start_ms: 3_000, end_ms: 4_000, text: "Hello world", is_final: false }),
    );

    expect(updated).toHaveLength(2);
    expect(updated[1]?.text).toBe("Hello world");
    expect(updated[1]?.is_final).toBe(false);
  });

  it("clears interim segment when final segment arrives on that track", () => {
    const initial = [
      seg({ id: "interim-me", track: "me", speaker_label: "Me", start_ms: 5_000, text: "Sh", is_final: false }),
      seg({ id: "interim-others", track: "others", start_ms: 6_000, text: "Ok", is_final: false }),
    ];

    const updated = mergeTranscriptSegment(
      initial,
      seg({ id: "final-me-1", track: "me", speaker_label: "Me", start_ms: 5_000, end_ms: 5_800, text: "Ship it", is_final: true }),
    );

    expect(updated.map((s) => s.id)).toEqual(["final-me-1", "interim-others"]);
    expect(updated[0]?.is_final).toBe(true);
    expect(updated[1]?.is_final).toBe(false);
  });
});
