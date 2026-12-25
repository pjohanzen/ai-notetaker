import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

import { useAppStore } from "../stores/appStore";
import { usePlayerStore } from "../stores/playerStore";
import { useWorkflowStore } from "../stores/workflowStore";
import { EnhancedNotes } from "./EnhancedNotes";
import { RecipesTab } from "./RecipesTab";
import { makeMeeting } from "./testSupport";

describe("EnhancedNotes", () => {
  beforeEach(() => {
    useAppStore.getState().resetForTests();
    useAppStore.setState({
      activeMeetingId: "m1",
      enhancedNotes: "Opening [00:01] and later [75:30]. [Docs](https://example.com)",
    });
  });

  afterEach(() => {
    cleanup();
  });

  it("seeks with two-second lead-in clamped at zero when citations are clicked", () => {
    render(<EnhancedNotes />);

    fireEvent.click(screen.getByRole("button", { name: "Play from 00:01" }));
    expect(usePlayerStore.getState().request).toMatchObject({
      meetingId: "m1",
      startMs: 1_000,
      seekMs: 0,
    });

    fireEvent.click(screen.getByRole("button", { name: "Play from 75:30" }));
    expect(usePlayerStore.getState().request).toMatchObject({
      meetingId: "m1",
      startMs: 4_530_000,
      seekMs: 4_528_000,
    });
  });

  it("prevents markdown links from navigating the app window", () => {
    render(<EnhancedNotes />);
    const link = screen.getByRole("link", { name: "Docs" });
    const event = new MouseEvent("click", { bubbles: true, cancelable: true });
    link.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
  });

  it("shows the provenance legend only when both kinds are present and marks user blocks", () => {
    useAppStore.setState({
      enhancedNotes: "From me\n\nFrom transcript",
      enhancedOrigins: ["user", "neutral", "ai"],
    });
    const { rerender } = render(<EnhancedNotes />);
    expect(
      screen.getByText("Stronger text keeps your own words. Dimmer text was added from the transcript."),
    ).toBeTruthy();
    expect(screen.getByText("From me").getAttribute("title")).toBe("From your notes");
    expect(screen.getByText("From transcript").getAttribute("title")).toBeNull();

    // Only user lines -> no legend
    useAppStore.setState({ enhancedOrigins: ["user", "neutral", "user"] });
    rerender(<EnhancedNotes />);
    expect(screen.queryByText(/Stronger text keeps your own words/)).toBeNull();

    // Length mismatch -> plain, no legend or title
    useAppStore.setState({ enhancedOrigins: ["user"] });
    rerender(<EnhancedNotes />);
    expect(screen.queryByText(/Stronger text keeps your own words/)).toBeNull();
    expect(screen.getByText("From me").getAttribute("title")).toBeNull();
  });

  it("strips class, style, title, and button elements when copying from enhanced notes", () => {
    useAppStore.setState({
      enhancedNotes: "Opening [00:05]\n\nFollow-up",
      enhancedOrigins: ["user", "neutral", "ai"],
    });
    render(<EnhancedNotes />);
    const article = screen.getByRole("article", { name: "Enhanced notes" });
    const range = document.createRange();
    range.selectNodeContents(article);
    const selection = window.getSelection();
    selection?.removeAllRanges();
    selection?.addRange(range);

    const setData = vi.fn();
    const copyEvent = new Event("copy", { bubbles: true, cancelable: true });
    Object.defineProperty(copyEvent, "clipboardData", { value: { setData } });
    article.dispatchEvent(copyEvent);

    expect(copyEvent.defaultPrevented).toBe(true);
    const htmlCall = setData.mock.calls.find(([type]) => type === "text/html");
    const plainCall = setData.mock.calls.find(([type]) => type === "text/plain");
    expect(htmlCall).toBeTruthy();
    expect(plainCall).toBeTruthy();
    const copiedHtml = htmlCall![1] as string;
    expect(copiedHtml).not.toMatch(/\bclass=/i);
    expect(copiedHtml).not.toMatch(/\bstyle=/i);
    expect(copiedHtml).not.toMatch(/\btitle=/i);
    expect(copiedHtml).not.toMatch(/<button\b/i);
    const copiedPlain = plainCall![1] as string;
    expect(copiedPlain).not.toContain("[00:05]");
    expect(copiedPlain).toBe("Opening\n\nFollow-up");
    selection?.removeAllRanges();
  });

  it("preserves indentation inside copied preformatted code blocks while stripping citations", () => {
    useAppStore.setState({
      enhancedNotes: "Opening [00:05]\n\n```ts\nfunction f() {\n  return 1;\n}\n```",
      enhancedOrigins: ["user", "neutral", "neutral", "neutral", "neutral", "neutral", "ai"],
    });
    render(<EnhancedNotes />);
    const article = screen.getByRole("article", { name: "Enhanced notes" });
    const range = document.createRange();
    range.selectNodeContents(article);
    const selection = window.getSelection();
    selection?.removeAllRanges();
    selection?.addRange(range);

    const setData = vi.fn();
    const copyEvent = new Event("copy", { bubbles: true, cancelable: true });
    Object.defineProperty(copyEvent, "clipboardData", { value: { setData } });
    article.dispatchEvent(copyEvent);

    expect(copyEvent.defaultPrevented).toBe(true);
    const htmlCall = setData.mock.calls.find(([type]) => type === "text/html");
    const plainCall = setData.mock.calls.find(([type]) => type === "text/plain");
    expect(htmlCall).toBeTruthy();
    expect(plainCall).toBeTruthy();

    const copiedHtml = htmlCall![1] as string;
    expect(copiedHtml).not.toContain("[00:05]");
    expect(copiedHtml).not.toMatch(/\bclass=/i);
    expect(copiedHtml).not.toMatch(/\btitle=/i);
    expect(copiedHtml).not.toMatch(/<button\b/i);
    expect(copiedHtml).toContain("  return 1;");

    const copiedPlain = plainCall![1] as string;
    expect(copiedPlain).not.toContain("[00:05]");
    expect(copiedPlain).toContain("Opening\n\nfunction f() {\n  return 1;\n}");
    selection?.removeAllRanges();
  });

  it("keeps recipe markdown runs unmarked even when enhanced notes have provenance", () => {
    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: makeMeeting("m1"),
      enhancedNotes: "Mine\n\nTheirs",
      enhancedOrigins: ["user", "neutral", "ai"],
    });
    useWorkflowStore.setState({
      recipes: [
        {
          id: "builtin:summary",
          name: "Summary",
          instructions: "Summarize",
          output_format: "markdown",
          built_in: true,
        },
      ],
      runs: [
        {
          id: "r1",
          meeting_id: "m1",
          recipe_id: "builtin:summary",
          recipe_name: "Summary",
          output_format: "markdown",
          output: "Recipe paragraph\n\nSecond paragraph",
          llm_provider: "anthropic",
          llm_model: "claude",
          created_at: "2026-01-05T10:00:00Z",
        },
      ],
    });
    const { container } = render(<RecipesTab />);
    expect(container.querySelector(".from-user")).toBeNull();
    expect(container.querySelector(".from-ai")).toBeNull();
    expect(container.querySelector('[title="From your notes"]')).toBeNull();
  });
});
