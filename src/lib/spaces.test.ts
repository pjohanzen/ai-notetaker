import { describe, expect, it } from "vitest";
import { inSpace, spaceLabel } from "./spaces";

describe("inSpace", () => {
  it("lets everything through without a filter", () => {
    expect(inSpace("", null)).toBe(true);
    expect(inSpace("Clients/Acme", null)).toBe(true);
  });

  it("keeps General to the vault folder itself", () => {
    expect(inSpace("", "")).toBe(true);
    expect(inSpace("Clients", "")).toBe(false);
  });

  it("includes the Spaces below a Space, and nothing that only starts with the same letters", () => {
    expect(inSpace("Clients", "Clients")).toBe(true);
    expect(inSpace("Clients/Acme", "Clients")).toBe(true);
    expect(inSpace("Clients/Acme/2026", "Clients")).toBe(true);
    expect(inSpace("Clients2", "Clients")).toBe(false);
    expect(inSpace("Clients2/Acme", "Clients")).toBe(false);
    expect(inSpace("", "Clients")).toBe(false);
    expect(inSpace("Clients", "Clients/Acme")).toBe(false);
  });
});

describe("spaceLabel", () => {
  it("names the vault folder General and a Space by its path", () => {
    expect(spaceLabel("")).toBe("General");
    expect(spaceLabel("Clients/Acme")).toBe("Clients/Acme");
  });
});
