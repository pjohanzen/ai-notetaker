import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));

import { useAppStore } from "../stores/appStore";
import { useRecordingStore } from "../stores/recordingStore";
import { TopBar } from "./TopBar";
import { BASE_SETTINGS, backend, makeMeeting } from "./testSupport";

function bleedSwitch(): HTMLButtonElement {
  return screen.getByRole("switch", { name: /Speaker bleed/ }) as HTMLButtonElement;
}

beforeEach(() => {
  invokeMock.mockReset();
  useAppStore.getState().resetForTests();
  useAppStore.setState({
    settings: BASE_SETTINGS,
    bootstrapped: true,
    activeMeetingId: "rec",
    activeMeeting: makeMeeting("rec"),
  });
});

afterEach(() => cleanup());

describe("the speaker-bleed switch", () => {
  it("is only there while recording", () => {
    render(<TopBar />);
    expect(screen.queryByRole("switch", { name: /Speaker bleed/ })).toBeNull();
    act(() =>
      useRecordingStore.getState().applyRecordingState({ meeting_id: "rec", elapsed_ms: 0 }),
    );
    expect(bleedSwitch().getAttribute("aria-checked")).toBe("false");
    expect(bleedSwitch().textContent).toBe("Speaker bleedOff");
    expect(bleedSwitch().title).toBe(
      "Turn on speaker-bleed suppression (for calls without headphones)",
    );
  });

  it("turns it on and takes the saved settings", async () => {
    invokeMock.mockImplementation(
      backend({
        set_echo_suppression: ({ enabled }: { enabled: boolean }) => ({
          ...BASE_SETTINGS,
          echo_suppression: enabled,
          stt_model: "from-rust",
        }),
      }),
    );
    useRecordingStore.getState().applyRecordingState({ meeting_id: "rec", elapsed_ms: 0 });
    render(<TopBar />);
    fireEvent.click(bleedSwitch());
    expect(invokeMock).toHaveBeenCalledWith("set_echo_suppression", { enabled: true });
    await waitFor(() => expect(useAppStore.getState().settings?.stt_model).toBe("from-rust"));
    expect(bleedSwitch().getAttribute("aria-checked")).toBe("true");
    expect(bleedSwitch().textContent).toBe("Speaker bleedOn");
  });

  it("goes back and says so when it fails", async () => {
    invokeMock.mockImplementation(
      backend({
        set_echo_suppression: () => {
          throw { kind: "audio", message: "The recording ended." };
        },
      }),
    );
    useRecordingStore.getState().applyRecordingState({ meeting_id: "rec", elapsed_ms: 0 });
    render(<TopBar />);
    fireEvent.click(bleedSwitch());
    expect(bleedSwitch().getAttribute("aria-checked")).toBe("true");
    await waitFor(() =>
      expect(useAppStore.getState().noticeError).toBe("The recording ended."),
    );
    expect(bleedSwitch().getAttribute("aria-checked")).toBe("false");
    expect(useAppStore.getState().settings?.echo_suppression).toBe(false);
  });
});
