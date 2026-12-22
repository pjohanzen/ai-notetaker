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
import { EnhancedNotes } from "./EnhancedNotes";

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
});
