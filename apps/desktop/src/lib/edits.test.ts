import { describe, expect, it } from "vitest";
import type { Edit, Word } from "@/types/core";
import { InvalidEditError, applyEdits, cleanText, joinWords, validateEdits } from "./edits";

// Same cases as `crates/ta-core/src/edit.rs`.

function words(text: string): Word[] {
  return text.split(" ").map((t, i) => ({
    text: t,
    t0: i,
    t1: i + 0.5,
    confidence: null,
    lang: null,
  }));
}

const del = (start: number, end: number, reason: Edit["reason"] = "filler"): Edit => ({
  op: "delete",
  span: { start, end },
  reason,
});

describe("joinWords", () => {
  it("no space before , . ) ] …", () => {
    expect(joinWords(["a", ",", "b", ".", "(c", ")", "[d", "]", "e", "…"])).toBe(
      "a, b. (c) [d] e…",
    );
  });
  it("keeps the French space before ? ! ; :", () => {
    expect(joinWords(["quoi", "?", "oui", "!", "a", ";", "b", ":"])).toBe("quoi ? oui ! a ; b :");
  });
  it("handles empty input", () => expect(joinWords([])).toBe(""));
});

describe("applyEdits", () => {
  it("self-repair deletion", () => {
    const w = words("rendez-vous lundi , non pardon , mardi");
    expect(applyEdits(w, [del(1, 6, "self_repair")])).toBe("rendez-vous mardi");
  });

  it("keeps code-switching words", () => {
    const w = words("euh on doit push la feature avant la deadline");
    expect(applyEdits(w, [del(0, 1)])).toBe("on doit push la feature avant la deadline");
  });

  it("replacement cannot introduce new words, unless from the glossary", () => {
    const w = words("on doit push la feature");
    const translate: Edit = {
      op: "replace",
      with: ["pousser"],
      span: { start: 2, end: 3 },
      reason: "other",
    };
    expect(() => applyEdits(w, [translate])).toThrow(InvalidEditError);
    expect(applyEdits(w, [translate], ["pousser"])).toBe("on doit pousser la feature");
  });

  it("replacement normalises case and punctuation like Rust", () => {
    const w = words("euh , on doit");
    const cap: Edit = { op: "replace", with: ["On"], span: { start: 0, end: 3 }, reason: "filler" };
    expect(applyEdits(w, [cap])).toBe("On doit");
  });

  it("rejects overlap and out of range", () => {
    const w = words("a b c d");
    expect(() => validateEdits(w, [del(0, 2), del(1, 3)])).toThrow(/overlapping/);
    expect(() => validateEdits(w, [del(2, 9)])).toThrow(/out of range/);
    expect(() => validateEdits(w, [del(2, 2)])).toThrow(/out of range/);
  });

  it("applies unsorted edits in word order", () => {
    const w = words("euh je je pense");
    expect(applyEdits(w, [del(1, 2, "repetition"), del(0, 1)])).toBe("je pense");
  });

  it("cleanText falls back to the verbatim on invalid edits", () => {
    const w = words("a b , c");
    expect(cleanText(w, [del(3, 9)])).toBe("a b, c");
  });
});
