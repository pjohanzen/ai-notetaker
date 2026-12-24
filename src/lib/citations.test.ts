import { describe, expect, it } from "vitest";
import {
  findCitations,
  formatMemoryCitationLabel,
  hasBothProvenanceKinds,
  parseCitation,
  renderEnhancedMarkdown,
  renderMemoryMarkdown,
  renderPlainTextWithCitations,
  stripProvenanceFromFragment,
} from "./citations";
import type { LineOrigin } from "../types/ipc";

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

  describe("provenance", () => {
    function parse(html: string): Document {
      return new DOMParser().parseFromString(html, "text/html");
    }

    it("marks paragraphs, keeps headings/dividers/code unmarked, and marks multi-line blocks user only when all non-neutral lines are user", () => {
      const md = [
        "# Heading",
        "",
        "---",
        "",
        "My line",
        "Still mine",
        "",
        "My first",
        "AI second",
        "",
        "Only AI",
        "",
        "```txt",
        "code line",
        "```",
      ].join("\n");
      const origins: LineOrigin[] = [
        "user", // # Heading (must stay unmarked)
        "neutral",
        "user", // --- (must stay unmarked)
        "neutral",
        "user",
        "user",
        "neutral",
        "user",
        "ai",
        "neutral",
        "ai",
        "neutral",
        "user", // fenced code (must stay unmarked)
        "ai",
        "user",
      ];

      const html = renderEnhancedMarkdown(md, origins);
      const doc = parse(html);
      expect(doc.querySelector("h1")?.getAttribute("class")).toBeNull();
      expect(doc.querySelector("hr")?.getAttribute("class")).toBeNull();
      expect(doc.querySelector("pre")?.getAttribute("class")).toBeNull();
      const codeClass = doc.querySelector("code")?.getAttribute("class") ?? "";
      expect(codeClass).not.toContain("from-user");
      expect(codeClass).not.toContain("from-ai");
      expect(doc.querySelector("code")?.getAttribute("title")).toBeNull();

      const paras = [...doc.querySelectorAll("p")];
      expect(paras).toHaveLength(3);
      expect(paras[0]?.getAttribute("class")).toBe("from-user");
      expect(paras[0]?.getAttribute("title")).toBe("From your notes");
      expect(paras[1]?.getAttribute("class")).toBe("from-ai");
      expect(paras[1]?.getAttribute("title")).toBeNull();
      expect(paras[2]?.getAttribute("class")).toBe("from-ai");
      expect(hasBothProvenanceKinds(html)).toBe(true);
    });

    it("handles tight lists, loose lists, and nested lists without marking parent li", () => {
      const tight = ["- user item", "- ai parent", "  - user child", "  - ai child", "- last user"].join("\n");
      const tightOrigins: LineOrigin[] = ["user", "ai", "user", "ai", "user"];
      const tightDoc = parse(renderEnhancedMarkdown(tight, tightOrigins));
      const topItems = [...tightDoc.querySelectorAll(":scope > body > ul > li")];
      expect(topItems).toHaveLength(3);
      expect(topItems[0]?.getAttribute("class")).toBe("from-user");
      expect(topItems[0]?.getAttribute("title")).toBe("From your notes");
      // Parent with nested list: li stays unmarked, own text span carries origin
      expect(topItems[1]?.getAttribute("class")).toBeNull();
      expect(topItems[1]?.querySelector(":scope > span")?.getAttribute("class")).toBe("from-ai");
      const nested = [...topItems[1]!.querySelectorAll(":scope > ul > li")];
      expect(nested[0]?.getAttribute("class")).toBe("from-user");
      expect(nested[0]?.getAttribute("title")).toBe("From your notes");
      expect(nested[1]?.getAttribute("class")).toBe("from-ai");
      expect(topItems[2]?.getAttribute("class")).toBe("from-user");

      const loose = ["- user parent", "", "  - ai child", "", "  - user child", "", "- trailing ai"].join("\n");
      const looseOrigins: LineOrigin[] = ["user", "neutral", "ai", "neutral", "user", "neutral", "ai"];
      const looseDoc = parse(renderEnhancedMarkdown(loose, looseOrigins));
      const looseTop = [...looseDoc.querySelectorAll(":scope > body > ul > li")];
      expect(looseTop).toHaveLength(2);
      expect(looseTop[0]?.getAttribute("class")).toBeNull();
      expect(looseTop[0]?.querySelector(":scope > p")?.getAttribute("class")).toBe("from-user");
      expect(looseTop[0]?.querySelector(":scope > p")?.getAttribute("title")).toBe("From your notes");
      const looseNested = [...looseTop[0]!.querySelectorAll(":scope > ul > li")];
      expect(looseNested[0]?.getAttribute("class")).toBe("from-ai");
      expect(looseNested[1]?.getAttribute("class")).toBe("from-user");
      expect(looseTop[1]?.getAttribute("class")).toBe("from-ai");
    });

    it("marks table rows individually and skips the delimiter row", () => {
      const md = ["| Owner | Task |", "| --- | --- |", "| Ana | Ship |", "| Ben | Review |"].join("\n");
      const origins: LineOrigin[] = ["user", "neutral", "ai", "user"];
      const doc = parse(renderEnhancedMarkdown(md, origins));
      const rows = [...doc.querySelectorAll("tr")];
      expect(rows).toHaveLength(3);
      expect(rows[0]?.getAttribute("class")).toBe("from-user");
      expect(rows[0]?.getAttribute("title")).toBe("From your notes");
      expect(rows[1]?.getAttribute("class")).toBe("from-ai");
      expect(rows[2]?.getAttribute("class")).toBe("from-user");
    });

    it("marks blockquotes and inner paragraphs accurately", () => {
      const md = ["> user line", ">", "> ai line"].join("\n");
      const origins: LineOrigin[] = ["user", "neutral", "ai"];
      const doc = parse(renderEnhancedMarkdown(md, origins));
      const quote = doc.querySelector("blockquote");
      expect(quote?.getAttribute("class")).toBe("from-ai");
      const paras = [...quote!.querySelectorAll("p")];
      expect(paras[0]?.getAttribute("class")).toBe("from-user");
      expect(paras[0]?.getAttribute("title")).toBe("From your notes");
      expect(paras[1]?.getAttribute("class")).toBe("from-ai");
    });

    it("counts lines accurately for a list immediately after a code block", () => {
      const md = ["```js", "const a = 1;", "```", "- mine", "- added"].join("\n");
      const origins: LineOrigin[] = ["neutral", "neutral", "neutral", "user", "ai"];
      const doc = parse(renderEnhancedMarkdown(md, origins));
      expect(doc.querySelector("pre")?.getAttribute("class")).toBeNull();
      const items = [...doc.querySelectorAll("li")];
      expect(items).toHaveLength(2);
      expect(items[0]?.getAttribute("class")).toBe("from-user");
      expect(items[0]?.getAttribute("title")).toBe("From your notes");
      expect(items[1]?.getAttribute("class")).toBe("from-ai");
    });

    it("renders plain without provenance when origins length mismatches", () => {
      const md = "Line one\n\nLine two";
      const html = renderEnhancedMarkdown(md, ["user"]);
      expect(html).not.toContain("from-user");
      expect(html).not.toContain("from-ai");
      expect(html).not.toContain("From your notes");
      expect(hasBothProvenanceKinds(html)).toBe(false);
    });

    it("still sanitises hostile Markdown when provenance is present", () => {
      const md = [
        "<script>window.__xss = 1</script>",
        '<img src="x" onerror="alert(1)">',
        '<button onclick="alert(2)">fake</button>',
        "[Click](javascript:alert(3))",
        "Safe line [00:12]",
      ].join("\n\n");
      const origins = md.split("\n").map((): LineOrigin => "user");
      const html = renderEnhancedMarkdown(md, origins);
      const doc = parse(html);
      expect(doc.querySelector("script")).toBeNull();
      expect(doc.querySelector("img")).toBeNull();
      expect(doc.querySelector("button")?.getAttribute("data-ms")).toBe("12000");
      expect(html.toLowerCase()).not.toContain("javascript:");
      expect(html.toLowerCase()).not.toContain("onerror");
      expect(html.toLowerCase()).not.toContain("onclick");
    });

    it("strips class, style, title, and button elements from copied fragments", () => {
      const wrapper = document.createElement("div");
      wrapper.innerHTML =
        '<p class="from-user" style="color:red" title="From your notes">Hello <button type="button" class="citation" data-ms="5000">[00:05]</button><span class="from-ai" title="x">world</span></p>';
      stripProvenanceFromFragment(wrapper);
      expect(wrapper.querySelector("button")).toBeNull();
      for (const el of wrapper.querySelectorAll("*")) {
        expect(el.hasAttribute("class")).toBe(false);
        expect(el.hasAttribute("style")).toBe(false);
        expect(el.hasAttribute("title")).toBe(false);
      }
      expect(wrapper.textContent).toContain("Hello");
      expect(wrapper.textContent).toContain("world");
    });
  });
});
