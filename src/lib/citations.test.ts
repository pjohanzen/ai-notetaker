import { describe, expect, it } from "vitest";
import {
  findCitations,
  formatMemoryCitationLabel,
  parseCitation,
  renderEnhancedMarkdown,
  renderMemoryMarkdown,
  renderPlainTextWithCitations,
} from "./citations";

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

  it("renders memory citations as links, drops unknown markers, escapes hostile titles, and leaves plain [MM:SS] alone", () => {
    const html = renderMemoryMarkdown(
      "Agreed in [[0]] and [[1]], ignore [[99]], keep [02:30] plain.",
      [
        {
          meeting_id: "m1",
          meeting_title: '<img src=x onerror="alert(1)"> Sync',
          created_at: "2026-01-05T09:00:00Z",
          start_ms: 65_000,
          has_audio: true,
        },
        {
          meeting_id: "m2",
          meeting_title: "Planning",
          created_at: "2026-01-06T09:00:00Z",
          start_ms: null,
          has_audio: false,
        },
      ],
    );

    const doc = new DOMParser().parseFromString(html, "text/html");
    expect(doc.querySelector("img")).toBeNull();
    expect(html).toContain("&lt;img");

    const buttons = [...doc.querySelectorAll(".memory-citation")];
    expect(buttons).toHaveLength(2);
    expect(buttons[0]?.hasAttribute("onerror")).toBe(false);
    expect(buttons[0]?.getAttribute("data-citation-index")).toBe("0");
    expect(buttons[0]?.textContent).toBe('[<img src=x onerror="alert(1)"> Sync @ 01:05]');
    expect(buttons[1]?.getAttribute("data-citation-index")).toBe("1");
    expect(buttons[1]?.textContent).toBe("[Planning]");

    expect(doc.querySelector("button.citation")).toBeNull();
    expect(doc.body.textContent).toContain("keep [02:30] plain");
    expect(doc.body.textContent).not.toContain("[[99]]");
  });

  it("shortens a long meeting title in the citation but not in its label", () => {
    const title = "Harbour pricing review with Northwind and finance";
    const html = renderMemoryMarkdown("On hold [[0]].", [
      {
        meeting_id: "m1",
        meeting_title: title,
        created_at: "2026-01-05T09:00:00Z",
        start_ms: 22_000,
        has_audio: true,
      },
    ]);
    const button = new DOMParser()
      .parseFromString(html, "text/html")
      .querySelector(".memory-citation");
    expect(button?.textContent).toBe("[Harbour pricing review with Northwi… @ 00:22]");
    expect(button?.getAttribute("aria-label")).toBe(`Open ${title} @ 00:22`);
  });

  it("renders plain text with [MM:SS] citation buttons and escapes hostile HTML", () => {
    const html = renderPlainTextWithCitations(
      'Note <img src=x onerror="alert(1)"> <script>x()</script> at [01:05].',
    );
    const doc = new DOMParser().parseFromString(html, "text/html");
    expect(doc.querySelector("img")).toBeNull();
    expect(doc.querySelector("script")).toBeNull();
    expect(doc.querySelector("[onerror]")).toBeNull();
    expect(html).toContain("&lt;img");
    expect(html).toContain("&lt;script&gt;");
    expect(doc.body.textContent).toContain('<img src=x onerror="alert(1)">');
    expect(doc.body.textContent).toContain("<script>x()</script>");

    const buttons = [...doc.querySelectorAll("button.citation")];
    expect(buttons).toHaveLength(1);
    expect(buttons[0]?.textContent).toBe("[01:05]");
    expect(buttons[0]?.getAttribute("data-ms")).toBe("65000");
  });

  it("formats memory citation labels consistently", () => {
    const label = formatMemoryCitationLabel({
      meeting_id: "m1",
      meeting_title: "Design review",
      created_at: "2026-01-05T09:00:00Z",
      start_ms: 90_000,
      has_audio: true,
    });
    expect(label).toEqual({
      display: "[Design review @ 01:30]",
      aria: "Open Design review @ 01:30",
    });
  });
});
