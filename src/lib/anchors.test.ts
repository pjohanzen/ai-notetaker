import { describe, expect, it } from "vitest";
import {
  bindAnchor,
  handleNotesEnter,
  maybeBindNewBullet,
  remapAnchors,
} from "./anchors";

describe("anchor remapping", () => {
  it("shifts anchors down when lines are inserted above", () => {
    const prev = "- budget\n- rollout";
    const next = "intro\n- budget\n- rollout";
    const anchors = [
      { line_index: 0, timestamp_ms: 10_000 },
      { line_index: 1, timestamp_ms: 25_000 },
    ];
    expect(remapAnchors(prev, next, anchors)).toEqual([
      { line_index: 1, timestamp_ms: 10_000 },
      { line_index: 2, timestamp_ms: 25_000 },
    ]);
  });

  it("shifts anchors down when pressing Enter at the start of an anchored line", () => {
    const prev = "- first";
    const next = "\n- first";
    const anchors = [{ line_index: 0, timestamp_ms: 5_000 }];
    expect(remapAnchors(prev, next, anchors)).toEqual([
      { line_index: 1, timestamp_ms: 5_000 },
    ]);
  });

  it("keeps earlier anchors and drops deleted lines", () => {
    const prev = "- one\n- two\n- three";
    const next = "- one\n- three";
    const anchors = [
      { line_index: 0, timestamp_ms: 1_000 },
      { line_index: 1, timestamp_ms: 2_000 },
      { line_index: 2, timestamp_ms: 3_000 },
    ];
    expect(remapAnchors(prev, next, anchors)).toEqual([
      { line_index: 0, timestamp_ms: 1_000 },
      { line_index: 1, timestamp_ms: 3_000 },
    ]);
  });

  it("drops anchor when the first line and its break are deleted", () => {
    const prev = "- one\n- two";
    const next = "- two";
    const anchors = [
      { line_index: 0, timestamp_ms: 1_000 },
      { line_index: 1, timestamp_ms: 4_000 },
    ];
    expect(remapAnchors(prev, next, anchors)).toEqual([
      { line_index: 0, timestamp_ms: 4_000 },
    ]);
  });

  it("keeps anchor when editing text inside the line", () => {
    const prev = "- budg";
    const next = "- budget approved";
    const anchors = [{ line_index: 0, timestamp_ms: 12_000 }];
    expect(remapAnchors(prev, next, anchors)).toEqual([
      { line_index: 0, timestamp_ms: 12_000 },
    ]);
  });

  it("remaps anchors accurately across multi-line paste", () => {
    const prev = "- top\n- bottom";
    const next = "- top\n- pasted 1\n- pasted 2\n- pasted 3\n- bottom";
    const anchors = [
      { line_index: 0, timestamp_ms: 1_000 },
      { line_index: 1, timestamp_ms: 9_000 },
    ];
    expect(remapAnchors(prev, next, anchors)).toEqual([
      { line_index: 0, timestamp_ms: 1_000 },
      { line_index: 4, timestamp_ms: 9_000 },
    ]);
  });

  it("remaps anchors accurately when pasting over a middle line", () => {
    const prev = "- top\n- middle\n- bottom";
    const next = "- top\n- a\n- b\n- bottom";
    const anchors = [
      { line_index: 0, timestamp_ms: 1_000 },
      { line_index: 1, timestamp_ms: 2_000 },
      { line_index: 2, timestamp_ms: 3_000 },
    ];
    expect(remapAnchors(prev, next, anchors)).toEqual([
      { line_index: 0, timestamp_ms: 1_000 },
      { line_index: 3, timestamp_ms: 3_000 },
    ]);
  });

  it("handles Enter on a bullet line while recording by binding the new line", () => {
    const res = handleNotesEnter(
      "- ask about budget",
      "- ask about budget".length,
      "- ask about budget".length,
      [{ line_index: 0, timestamp_ms: 5_000 }],
      true,
      14_500,
    );
    expect(res.didHandle).toBe(true);
    expect(res.text).toBe("- ask about budget\n- ");
    expect(res.anchors).toEqual([
      { line_index: 0, timestamp_ms: 5_000 },
      { line_index: 1, timestamp_ms: 14_500 },
    ]);
  });

  it("exits bullet list on Enter when the bullet line is empty", () => {
    const res = handleNotesEnter(
      "- first\n- ",
      "- first\n- ".length,
      "- first\n- ".length,
      [
        { line_index: 0, timestamp_ms: 5_000 },
        { line_index: 1, timestamp_ms: 9_000 },
      ],
      true,
      12_000,
    );
    expect(res.didHandle).toBe(true);
    expect(res.text).toBe("- first\n");
    expect(res.anchors).toEqual([{ line_index: 0, timestamp_ms: 5_000 }]);
  });

  it("binds a newly typed bullet prefix on an unanchored line", () => {
    const next = maybeBindNewBullet("", "- ", 2, [], 8_200);
    expect(next).toEqual([{ line_index: 0, timestamp_ms: 8_200 }]);
  });

  it("rebinds an existing line anchor with bindAnchor", () => {
    const updated = bindAnchor(
      [
        { line_index: 0, timestamp_ms: 1_000 },
        { line_index: 2, timestamp_ms: 5_000 },
      ],
      2,
      19_000,
    );
    expect(updated).toEqual([
      { line_index: 0, timestamp_ms: 1_000 },
      { line_index: 2, timestamp_ms: 19_000 },
    ]);
  });
});
