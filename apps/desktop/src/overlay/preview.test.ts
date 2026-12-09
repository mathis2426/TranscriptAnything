import { describe, expect, it } from "vitest";
import { formatElapsed, isOverlayDemo, isOverlayRoute, previewText, shortcutMode } from "./preview";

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

describe("overlay demo", () => {
  it("is only enabled by an explicit flag", () => {
    expect(isOverlayDemo("#/overlay?demo")).toBe(true);
    expect(isOverlayDemo("#/overlay?x=1&demo")).toBe(true);
    expect(isOverlayDemo("#/overlay")).toBe(false);
    expect(isOverlayDemo("#dictation?demo")).toBe(false);
  });
});

describe("shortcutMode", () => {
  it("reads the Rust payload", () => {
    expect(shortcutMode({ mode: "push_to_talk" })).toBe("push_to_talk");
    expect(shortcutMode({ mode: "toggle" })).toBe("toggle");
  });

  it("ignores malformed payloads", () => {
    expect(shortcutMode(null)).toBeNull();
    expect(shortcutMode({ mode: "hold" })).toBeNull();
    expect(shortcutMode("toggle")).toBeNull();
  });
});

describe("formatElapsed", () => {
  it("formats minutes and seconds", () => {
    expect(formatElapsed(0)).toBe("0:00");
    expect(formatElapsed(7_900)).toBe("0:07");
    expect(formatElapsed(125_000)).toBe("2:05");
    expect(formatElapsed(-5)).toBe("0:00");
  });
});
