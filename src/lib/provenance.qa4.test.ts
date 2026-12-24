import { describe, expect, it } from "vitest";
import type { LineOrigin } from "../types/ipc";
import {
  hasBothProvenanceKinds,
  renderEnhancedMarkdown,
  renderMemoryMarkdown,
  stripProvenanceFromFragment,
} from "./citations";

describe("QA-2 provenance adversarial tests", () => {
  it("falls back to plain rendering when enhanced_origins is empty", () => {
    const md = "First line\n\nSecond line";
    const html = renderEnhancedMarkdown(md, []);
    expect(html).not.toContain("from-user");
    expect(html).not.toContain("from-ai");
    expect(html).not.toContain("From your notes");
    expect(hasBothProvenanceKinds(html)).toBe(false);
  });

  it("falls back to plain rendering when enhanced_origins is too short", () => {
    const md = "Line one\n\nLine two";
    const origins: LineOrigin[] = ["user", "neutral"];
    const html = renderEnhancedMarkdown(md, origins);
    expect(html).not.toContain("from-user");
    expect(html).not.toContain("from-ai");
  });

  it("falls back to plain rendering when enhanced_origins is too long", () => {
    const md = "Line one\n\nLine two";
    const origins: LineOrigin[] = ["user", "neutral", "ai", "ai"];
    const html = renderEnhancedMarkdown(md, origins);
    expect(html).not.toContain("from-user");
    expect(html).not.toContain("from-ai");
  });

  it("sanitises hostile Markdown even with provenance enabled", () => {
    const md = [
      "<script>alert(1)</script> safe text",
      "",
      "<img src=x onerror=alert(2)>",
      "",
      "[evil](javascript:alert(3))",
      "",
      "[ok](https://example.com \"tip\")",
      "",
      "```html",
      "<script>alert(4)</script>",
      "```",
    ].join("\n");
    const origins: LineOrigin[] = [
      "user",
      "neutral",
      "ai",
      "neutral",
      "user",
      "neutral",
      "ai",
      "neutral",
      "neutral",
      "neutral",
      "neutral",
    ];
    const html = renderEnhancedMarkdown(md, origins);
    expect(html).not.toContain("<script");
    expect(html).not.toContain("onerror");
    expect(html).not.toContain("javascript:");
    expect(html).not.toContain("<img");
    expect(html).toContain("https://example.com");
  });

  it("handles CRLF line endings with provenance line counts", () => {
    const md = "## Summary\r\n\r\nUser note\r\n\r\nTranscript addition";
    const origins: LineOrigin[] = ["neutral", "neutral", "user", "neutral", "ai"];
    const html = renderEnhancedMarkdown(md, origins);
    expect(html).toContain('class="from-user"');
    expect(html).toContain('class="from-ai"');
    expect(hasBothProvenanceKinds(html)).toBe(true);
  });

  it("keeps multi-line paragraph as from-ai when mixed with user line", () => {
    const md = "my line\nadded from transcript";
    const origins: LineOrigin[] = ["user", "ai"];
    const html = renderEnhancedMarkdown(md, origins);
    expect(html).toContain('<p class="from-ai">');
    expect(html).not.toContain("from-user");
  });

  it("keeps headings, dividers, and fenced code blocks unmarked", () => {
    const md = [
      "# Title",
      "",
      "---",
      "",
      "```ts",
      "const x = 1;",
      "```",
      "",
      "- after code",
    ].join("\n");
    const origins: LineOrigin[] = [
      "user",
      "neutral",
      "ai",
      "neutral",
      "user",
      "user",
      "user",
      "neutral",
      "user",
    ];
    const html = renderEnhancedMarkdown(md, origins);
    const doc = new DOMParser().parseFromString(html, "text/html");
    expect(doc.querySelector("h1")?.getAttribute("class")).toBeNull();
    expect(doc.querySelector("hr")?.getAttribute("class")).toBeNull();
    expect(doc.querySelector("pre")?.getAttribute("class")).toBeNull();
    expect(doc.querySelector("li")?.getAttribute("class")).toBe("from-user");
  });

  it("marks nested list item own text without marking the parent li", () => {
    const md = [
      "- Parent from user",
      "  - Child from ai",
      "  - Child from user",
    ].join("\n");
    const origins: LineOrigin[] = ["user", "ai", "user"];
    const html = renderEnhancedMarkdown(md, origins);
    const doc = new DOMParser().parseFromString(html, "text/html");
    const outerLi = doc.querySelector("ul > li");
    expect(outerLi?.getAttribute("class")).toBeNull();
    const ownSpan = outerLi?.querySelector(":scope > span");
    expect(ownSpan?.getAttribute("class")).toBe("from-user");
    const nested = outerLi?.querySelectorAll("ul > li");
    expect(nested?.[0]?.getAttribute("class")).toBe("from-ai");
    expect(nested?.[1]?.getAttribute("class")).toBe("from-user");
  });

  it("marks loose nested list items independently", () => {
    const md = [
      "- Parent from user",
      "",
      "  - Child from ai",
      "",
      "- Sibling from ai",
    ].join("\n");
    const origins: LineOrigin[] = ["user", "neutral", "ai", "neutral", "ai"];
    const html = renderEnhancedMarkdown(md, origins);
    const doc = new DOMParser().parseFromString(html, "text/html");
    const topItems = doc.body.querySelectorAll(":scope > ul > li");
    expect(topItems.length).toBe(2);
    expect(topItems[0]?.getAttribute("class")).toBeNull();
    expect(topItems[0]?.querySelector(":scope > p")?.getAttribute("class")).toBe("from-user");
    expect(topItems[0]?.querySelector("ul > li")?.getAttribute("class")).toBe("from-ai");
    expect(topItems[1]?.getAttribute("class")).toBe("from-ai");
  });

  it("marks table header and body rows individually", () => {
    const md = [
      "| Owner | Action |",
      "| --- | --- |",
      "| Tom | Estimate |",
      "| Dana | Cap |",
    ].join("\n");
    const origins: LineOrigin[] = ["neutral", "neutral", "user", "ai"];
    const html = renderEnhancedMarkdown(md, origins);
    const doc = new DOMParser().parseFromString(html, "text/html");
    const rows = doc.querySelectorAll("tbody tr");
    expect(rows[0]?.getAttribute("class")).toBe("from-user");
    expect(rows[1]?.getAttribute("class")).toBe("from-ai");
  });

  it("never puts provenance classes on recipe/memory markdown without origins", () => {
    const md = "- One [01:23]\n- Two [[0]]";
    const recipeHtml = renderEnhancedMarkdown(md);
    const memoryHtml = renderMemoryMarkdown(md, [
      {
        meeting_id: "m1",
        meeting_title: "Sync",
        created_at: "2026-01-01T00:00:00Z",
        start_ms: 1000,
        has_audio: true,
      },
    ]);
    expect(recipeHtml).not.toContain("from-user");
    expect(recipeHtml).not.toContain("from-ai");
    expect(memoryHtml).not.toContain("from-user");
    expect(memoryHtml).not.toContain("from-ai");
  });

  it("stripProvenanceFromFragment removes class, style, title, and button elements", () => {
    const div = document.createElement("div");
    div.innerHTML =
      '<p class="from-user" style="color:red" title="From your notes">Hello <button type="button" class="citation" data-ms="1000">[00:01]</button> <span class="from-ai" title="x">world</span></p>';
    stripProvenanceFromFragment(div);
    expect(div.innerHTML).not.toContain("class=");
    expect(div.innerHTML).not.toContain("style=");
    expect(div.innerHTML).not.toContain("title=");
    expect(div.innerHTML).not.toContain("<button");
    expect(div.textContent).toContain("Hello");
    expect(div.textContent).toContain("world");
  });

  it("handles mid-line selection starting inside a from-user paragraph when stripping provenance", () => {
    const doc = document.createElement("div");
    doc.innerHTML = renderEnhancedMarkdown("Alpha beta gamma [00:12] delta", ["user"]);
    const p = doc.querySelector("p")!;
    const textNode = p.firstChild as Text;
    const range = document.createRange();
    range.setStart(textNode, 6); // starts at "beta..."
    range.setEnd(p.lastChild as Text, 6); // ends at " delta"

    const wrapper = document.createElement("div");
    wrapper.appendChild(range.cloneContents());
    stripProvenanceFromFragment(wrapper);

    expect(wrapper.innerHTML).not.toContain("from-user");
    expect(wrapper.innerHTML).not.toContain("title=");
    expect(wrapper.innerHTML).not.toContain("<button");
    expect(wrapper.textContent).toContain("beta gamma");
    expect(wrapper.textContent).toContain("delta");
  });

  it("QA-2 check: CRLF with trailing blank line and blockquote", () => {
    const md = "> Quoted user line\r\n> Second quote line\r\n\r\nAdded by AI\r\n";
    const origins: LineOrigin[] = ["user", "user", "neutral", "ai", "neutral"];
    const html = renderEnhancedMarkdown(md, origins);
    const doc = new DOMParser().parseFromString(html, "text/html");
    expect(doc.querySelector("blockquote")?.getAttribute("class")).toBe("from-user");
    expect(doc.querySelector("blockquote")?.nextElementSibling?.getAttribute("class")).toBe("from-ai");
  });
});
