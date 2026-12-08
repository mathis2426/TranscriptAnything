// Pure rendering model of a live segment (doc 06, §2.6): which tokens to
// show, in which visual state, for the verbatim or the cleaned layer.

import type { Segment } from "@/types/core";
import { attachesToPrevious, sortedEdits, validateEdits } from "./edits";

export type TokenKind =
  /** Will not change any more (stable prefix, final or cleaned text). */
  | "stable"
  /** Unstable tail of a provisional hypothesis (greyed out). */
  | "provisional"
  /** Verbatim word removed by the cleaning pass, shown struck through. */
  | "deleted"
  /** Word introduced by a `replace` edit, when corrections are shown. */
  | "inserted";

export interface Token {
  text: string;
  kind: TokenKind;
  /** Whether a space is rendered before the token (same rule as `joinWords`). */
  spaceBefore: boolean;
}

export type Layer = "verbatim" | "clean";

export interface ViewOptions {
  layer: Layer;
  /** Show removed words struck through ("montrer les corrections"). */
  showCorrections: boolean;
  /** Show the unstable tail of provisional segments (`LiveParams`). */
  showUnstableTail: boolean;
}

/** Whether the cleaning pass has run on this segment. */
export function isCleaned(segment: Segment): boolean {
  return segment.state === "cleaned" || segment.state === "sealed";
}

/** Whether the segment has valid edits that change its text. */
export function hasCleaning(segment: Segment): boolean {
  if (!isCleaned(segment) || segment.edits.length === 0) return false;
  try {
    validateEdits(segment.words, segment.edits);
    return true;
  } catch {
    return false;
  }
}

function withSpacing(raw: Array<Omit<Token, "spaceBefore">>): Token[] {
  return raw.map((t, i) => ({
    ...t,
    spaceBefore: i > 0 && !attachesToPrevious(t.text),
  }));
}

/** The verbatim words, with the spans touched by edits marked as deleted. */
export function verbatimTokens(segment: Segment): Token[] {
  const removed = new Set<number>();
  if (hasCleaning(segment)) {
    for (const e of segment.edits) {
      for (let i = e.span.start; i < e.span.end; i++) removed.add(i);
    }
  }
  return withSpacing(
    segment.words.map((w, i) => ({
      text: w.text,
      kind: removed.has(i) ? "deleted" : "stable",
    })),
  );
}

export function segmentTokens(segment: Segment, opts: ViewOptions): Token[] {
  const { words } = segment;

  if (segment.state === "provisional") {
    const stableLen = Math.min(segment.stable_len, words.length);
    const raw: Array<Omit<Token, "spaceBefore">> = [];
    words.forEach((w, i) => {
      if (i < stableLen) raw.push({ text: w.text, kind: "stable" });
      else if (opts.showUnstableTail) raw.push({ text: w.text, kind: "provisional" });
    });
    return withSpacing(raw);
  }

  if (opts.layer === "verbatim" || !hasCleaning(segment)) {
    return withSpacing(words.map((w) => ({ text: w.text, kind: "stable" })));
  }

  const raw: Array<Omit<Token, "spaceBefore">> = [];
  let i = 0;
  for (const e of sortedEdits(segment.edits)) {
    for (const w of words.slice(i, e.span.start)) raw.push({ text: w.text, kind: "stable" });
    if (opts.showCorrections) {
      for (const w of words.slice(e.span.start, e.span.end)) {
        raw.push({ text: w.text, kind: "deleted" });
      }
    }
    if (e.op === "replace") {
      for (const text of e.with) {
        raw.push({ text, kind: opts.showCorrections ? "inserted" : "stable" });
      }
    }
    i = e.span.end;
  }
  for (const w of words.slice(i)) raw.push({ text: w.text, kind: "stable" });
  return withSpacing(raw);
}

/** Identity of a token for the word diff: a struck word differs from a kept one. */
export function tokenDiffKey(t: Token): string {
  return t.kind === "deleted" ? `\u0000${t.text}` : t.text;
}
