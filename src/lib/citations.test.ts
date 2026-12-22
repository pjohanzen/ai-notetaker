import { describe, expect, it } from "vitest";
import { findCitations, parseCitation, renderEnhancedMarkdown } from "./citations";

describe("citations", () => {
  it("parses uncapped minutes like [75:30] and rejects invalid seconds like [99:99]", () => {
    expect(parseCitation("75", "30")).toBe((75 * 60 + 30) * 1000);
    expect(parseCitation("00", "05")).toBe(5_000);
    expect(parseCitation("99", "99")).toBeNull();
    expect(parseCitation("01", "60")).toBeNull();
    expect(parseCitation("1", "30")).toBeNull();
  });

  it("finds adjacent citations and skips invalid ones", () => {
    const found = findCitations("Discussed [01:10][75:30] and ignored [99:99] [02:60].");
    expect(found.map((c) => [c.label, c.ms])).toEqual([
      ["[01:10]", 70_000],
      ["[75:30]", 4_530_000],
    ]);
  });

  it("renders citation buttons outside code and skips code blocks and inline code", () => {
    const md = [
      "Ship decision [75:30][01:02] and ignore [99:99].",
      "",
      "Inline code `[04:20]` stays literal.",
      "",
      "```txt",
      "Fenced [05:10] stays literal.",
      "```",
    ].join("\n");

    const html = renderEnhancedMarkdown(md);
    const doc = new DOMParser().parseFromString(html, "text/html");
    const buttons = [...doc.querySelectorAll("button.citation")];

    expect(buttons.map((b) => [b.textContent, b.getAttribute("data-ms")])).toEqual([
      ["[75:30]", "4530000"],
      ["[01:02]", "62000"],
    ]);

    expect(doc.querySelector("code")?.textContent).toBe("[04:20]");
    expect(doc.querySelector("pre code")?.textContent).toContain("[05:10]");
  });

  it("neutralises raw HTML and dangerous links in LLM output", () => {
    const md = [
      "<script>window.__xss = 1</script>",
      '<img src="x" onerror="alert(1)">',
      '<button onclick="alert(2)">fake</button>',
      "[Click](javascript:alert(3))",
      "[Safe](https://example.com)",
    ].join("\n\n");

    const html = renderEnhancedMarkdown(md);
    const doc = new DOMParser().parseFromString(html, "text/html");

    expect(doc.querySelector("script")).toBeNull();
    expect(doc.querySelector("img")).toBeNull();
    expect(doc.querySelector("button")).toBeNull();
    expect(html.toLowerCase()).not.toContain("javascript:");
    expect(html.toLowerCase()).not.toContain("onerror");
    expect(html.toLowerCase()).not.toContain("onclick");
    expect(doc.querySelector("a")?.getAttribute("href")).toBe("https://example.com");
  });
});
