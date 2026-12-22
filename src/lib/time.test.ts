import { describe, expect, it } from "vitest";
import { formatTimestamp, seekStartMs } from "./time";

describe("time helpers", () => {
  it("formats uncapped minutes as MM:SS", () => {
    expect(formatTimestamp(0)).toBe("00:00");
    expect(formatTimestamp(-5000)).toBe("00:00");
    expect(formatTimestamp(65_900)).toBe("01:05");
    expect(formatTimestamp((75 * 60 + 30) * 1000)).toBe("75:30");
  });

  it("applies two-second lead-in clamped at zero", () => {
    expect(seekStartMs(0)).toBe(0);
    expect(seekStartMs(1_500)).toBe(0);
    expect(seekStartMs(2_000)).toBe(0);
    expect(seekStartMs(10_000)).toBe(8_000);
  });
});
