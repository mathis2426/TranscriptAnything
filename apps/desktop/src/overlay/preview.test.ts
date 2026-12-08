import { describe, expect, it } from "vitest";
import { isOverlayRoute, previewText } from "./preview";

describe("overlay route", () => {
  it("matches only the overlay hash", () => {
    expect(isOverlayRoute("#/overlay")).toBe(true);
    expect(isOverlayRoute("#/overlay/debug")).toBe(true);
    expect(isOverlayRoute("")).toBe(false);
    expect(isOverlayRoute("#/")).toBe(false);
    expect(isOverlayRoute("#/overlayer")).toBe(false);
  });
});

describe("previewText", () => {
  it("reads the Rust payload", () => {
    expect(previewText({ text: "Ça marche : déjà testé ?" })).toBe("Ça marche : déjà testé ?");
    expect(previewText("brut")).toBe("brut");
  });

  it("ignores malformed payloads", () => {
    expect(previewText(null)).toBe("");
    expect(previewText({ text: 3 })).toBe("");
    expect(previewText(42)).toBe("");
  });
});
