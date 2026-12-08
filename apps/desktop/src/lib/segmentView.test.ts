import { describe, expect, it } from "vitest";
import type { Edit, Segment, SegmentState } from "@/types/core";
import { type Token, type ViewOptions, segmentTokens, verbatimTokens } from "./segmentView";

function seg(text: string, state: SegmentState, stable_len: number, edits: Edit[] = []): Segment {
  return {
    id: 1,
    rev: 0,
    state,
    track: "mic",
    speaker: null,
    words: text.split(" ").map((t, i) => ({ text: t, t0: i, t1: i + 1, confidence: null, lang: null })),
    stable_len,
    edits,
  };
}

const opts = (o: Partial<ViewOptions> = {}): ViewOptions => ({
  layer: "clean",
  showCorrections: false,
  showUnstableTail: true,
  ...o,
});

/** Renders tokens as text, `~x~` for deleted and `_x_` for provisional words. */
function render(tokens: Token[]): string {
  return tokens
    .map((t) => {
      const w = t.kind === "deleted" ? `~${t.text}~` : t.kind === "provisional" ? `_${t.text}_` : t.text;
      return (t.spaceBefore ? " " : "") + w;
    })
    .join("");
}

const repair = seg("rendez-vous lundi , non pardon , mardi", "cleaned", 7, [
  { op: "delete", span: { start: 1, end: 6 }, reason: "self_repair" },
]);

describe("segmentTokens", () => {
  it("provisional: stable prefix then greyed tail", () => {
    const s = seg("on doit push la", "provisional", 2);
    expect(render(segmentTokens(s, opts()))).toBe("on doit _push_ _la_");
    expect(render(segmentTokens(s, opts({ showUnstableTail: false })))).toBe("on doit");
  });

  it("final: everything stable", () => {
    expect(render(segmentTokens(seg("a , b", "final", 0), opts()))).toBe("a, b");
  });

  it("cleaned layer applies edits", () => {
    expect(render(segmentTokens(repair, opts()))).toBe("rendez-vous mardi");
  });

  it("show corrections strikes the removed words", () => {
    expect(render(segmentTokens(repair, opts({ showCorrections: true })))).toBe(
      "rendez-vous ~lundi~~,~ ~non~ ~pardon~~,~ mardi",
    );
  });

  it("verbatim layer ignores edits", () => {
    expect(render(segmentTokens(repair, opts({ layer: "verbatim" })))).toBe(
      "rendez-vous lundi, non pardon, mardi",
    );
  });

  it("replace edits insert their words", () => {
    const s = seg("Euh , on doit", "cleaned", 4, [
      { op: "replace", with: ["On"], span: { start: 0, end: 3 }, reason: "filler" },
    ]);
    expect(render(segmentTokens(s, opts()))).toBe("On doit");
    const shown = segmentTokens(s, opts({ showCorrections: true }));
    expect(render(shown)).toBe("~Euh~~,~ ~on~ On doit");
    expect(shown.find((t) => t.text === "On")?.kind).toBe("inserted");
  });

  it("invalid edits fall back to the verbatim", () => {
    const s = seg("a b", "cleaned", 2, [{ op: "delete", span: { start: 1, end: 5 }, reason: "other" }]);
    expect(render(segmentTokens(s, opts()))).toBe("a b");
  });
});

describe("verbatimTokens", () => {
  it("marks the edited spans for the hover card", () => {
    expect(render(verbatimTokens(repair))).toBe("rendez-vous ~lundi~~,~ ~non~ ~pardon~~,~ mardi");
  });
});
