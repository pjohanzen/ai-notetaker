import { act, render, screen } from "@testing-library/react";
import { Profiler } from "react";
import { describe, expect, it } from "vitest";
import { emitAudioLevel } from "../lib/levelBus";
import { LevelMeters } from "./LevelMeters";

describe("LevelMeters", () => {
  it("updates scaleX directly via refs without re-rendering React on audio-level events", () => {
    let renderCount = 0;

    render(
      <Profiler
        id="meters"
        onRender={() => {
          renderCount += 1;
        }}
      >
        <LevelMeters active />
      </Profiler>,
    );

    const rendersAfterMount = renderCount;
    const micBar = screen.getByTestId("meter-mic");
    const sysBar = screen.getByTestId("meter-system");

    act(() => {
      for (let i = 1; i <= 20; i++) {
        emitAudioLevel({
          mic_peak: Math.min(1, i / 20),
          system_peak: Math.min(1, i / 40),
          elapsed_ms: i * 80,
        });
      }
    });

    expect(renderCount).toBe(rendersAfterMount);
    expect(micBar.style.transform).toBe("scaleX(1)");
    expect(sysBar.style.transform).toBe("scaleX(0.5)");
  });
});
