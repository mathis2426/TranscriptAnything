// Mirror of `crates/ta-core/src/edit.rs` and `transcript::join_words`.

import type { Edit, Word } from "@/types/core";

/** Tokens glued to the previous word (French typography keeps `? ! ; :` spaced). */
const NO_SPACE_BEFORE = [",", ".", ")", "]", "…"];

/** Whether `token` is written without a space before it. */
export function attachesToPrevious(token: string): boolean {
  return NO_SPACE_BEFORE.some((p) => token.startsWith(p));
}

/** Joins tokens with spaces, without a space before `,` `.` `)` `]` `…`. */
export function joinWords(tokens: Iterable<string>): string {
  let out = "";
  for (const t of tokens) {
    if (out.length > 0 && !attachesToPrevious(t)) out += " ";
    out += t;
  }
  return out;
}

export class InvalidEditError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "InvalidEditError";
  }
}

/** Same as Rust: trims non-alphanumeric chars at both ends, lowercases. */
function normalize(word: string): string {
  return word.replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, "").toLowerCase();
}

/**
 * Checks that `edits` are in range, do not overlap, and only replace with
 * words already present in `words` or in `glossary`. Throws `InvalidEditError`.
 */
export function validateEdits(
  words: readonly Word[],
  edits: readonly Edit[],
  glossary: readonly string[] = [],
): void {
  const spans = edits.map((e) => e.span).sort((a, b) => a.start - b.start);
  for (const s of spans) {
    if (s.start >= s.end || s.end > words.length) {
      throw new InvalidEditError(
        `span ${s.start}..${s.end} out of range for ${words.length} words`,
      );
    }
  }
  for (let i = 1; i < spans.length; i++) {
    const prev = spans[i - 1]!;
    const cur = spans[i]!;
    if (cur.start < prev.end) {
      throw new InvalidEditError(
        `overlapping spans ${prev.start}..${prev.end} and ${cur.start}..${cur.end}`,
      );
    }
  }
  const allowed = new Set([
    ...words.map((w) => normalize(w.text)),
    ...glossary.map(normalize),
  ]);
  for (const e of edits) {
    if (e.op !== "replace") continue;
    const bad = e.with.find((w) => !allowed.has(normalize(w)));
    if (bad !== undefined) {
      throw new InvalidEditError(
        `replacement word "${bad}" is neither in the segment nor in the glossary`,
      );
    }
  }
}

/** Edits sorted by span start (input order is not significant). */
export function sortedEdits(edits: readonly Edit[]): Edit[] {
  return [...edits].sort((a, b) => a.span.start - b.span.start);
}

/** Applies `edits` to `words` and returns the cleaned tokens. Throws if invalid. */
export function applyEditsToTokens(
  words: readonly Word[],
  edits: readonly Edit[],
  glossary: readonly string[] = [],
): string[] {
  validateEdits(words, edits, glossary);
  const out: string[] = [];
  let i = 0;
  for (const e of sortedEdits(edits)) {
    for (const w of words.slice(i, e.span.start)) out.push(w.text);
    if (e.op === "replace") out.push(...e.with);
    i = e.span.end;
  }
  for (const w of words.slice(i)) out.push(w.text);
  return out;
}

/** Applies `edits` to `words` and returns the cleaned text. Throws if invalid. */
export function applyEdits(
  words: readonly Word[],
  edits: readonly Edit[],
  glossary: readonly string[] = [],
): string {
  return joinWords(applyEditsToTokens(words, edits, glossary));
}

/** Mirror of `Segment::clean`: falls back to the verbatim on invalid edits. */
export function cleanText(words: readonly Word[], edits: readonly Edit[]): string {
  try {
    return applyEdits(words, edits);
  } catch {
    return joinWords(words.map((w) => w.text));
  }
}
