import { render, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

const unlistenSpy = vi.fn();
const resolvers: Array<(fn: () => void) => void> = [];

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(
    () =>
      new Promise<() => void>((resolve) => {
        resolvers.push(resolve);
      }),
  ),
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: () => Promise.resolve(() => {}),
  }),
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    onCloseRequested: () => Promise.resolve(() => {}),
  }),
}));

import { useBackendEvents } from "./useBackendEvents";

function Harness() {
  useBackendEvents(() => {});
  return null;
}

describe("useBackendEvents", () => {
  it("cleans up listeners that resolve after unmount", async () => {
    const { unmount } = render(<Harness />);
    unmount();

    for (const resolve of resolvers) {
      resolve(unlistenSpy);
    }

    await waitFor(() => {
      expect(unlistenSpy).toHaveBeenCalledTimes(resolvers.length);
    });
  });
});
