import { describe, expect, it } from "vitest";
import { MATCH_END, MATCH_START } from "../types/ipc";
import { splitSearchSnippet } from "./search";

describe("splitSearchSnippet", () => {
  it("splits matched segments into plain text runs without interpreting HTML", () => {
    const raw = `Found ${MATCH_START}<script>alert(1)</script>${MATCH_END} here`;
    expect(splitSearchSnippet(raw)).toEqual([
      { text: "Found ", matched: false },
      { text: "<script>alert(1)</script>", matched: true },
      { text: " here", matched: false },
    ]);
  });

  it("handles multiple matches and unclosed markers safely", () => {
    const raw = `${MATCH_START}one${MATCH_END} and ${MATCH_START}two`;
    expect(splitSearchSnippet(raw)).toEqual([
      { text: "one", matched: true },
      { text: " and ", matched: false },
      { text: "two", matched: true },
    ]);
  });
});
