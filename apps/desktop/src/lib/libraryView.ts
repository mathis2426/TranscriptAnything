// Pure display helpers of the library screens (dates, durations, search
// highlights, transcript lines).

import type { Locale } from "@/i18n/messages";
import type { Segment, SpeakerId, Transcript } from "@/types/core";
import type { Highlight, Origin } from "@/types/library";
import { cleanText } from "./edits";

const DAY_MS = 86_400_000;

/** Dot colour of an origin (same tones as the Accueil choices). */
export const ORIGIN_DOT: Record<Origin, string> = {
  meeting: "bg-primary",
  dictation: "bg-live",
  import: "bg-cleaned",
};

function startOfDay(d: Date): number {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
}

export type DayLabel = { kind: "today" } | { kind: "yesterday" } | { kind: "date"; text: string };

/** « Aujourd'hui », « Hier », or a short date (« 4 déc. », « 4 déc. 2025 »). */
export function dayLabel(createdAt: string, now: Date, locale: Locale): DayLabel {
  const date = new Date(createdAt);
  if (Number.isNaN(date.getTime())) return { kind: "date", text: createdAt };
  const days = Math.round((startOfDay(now) - startOfDay(date)) / DAY_MS);
  if (days === 0) return { kind: "today" };
  if (days === 1) return { kind: "yesterday" };
  const sameYear = date.getFullYear() === now.getFullYear();
  const text = date.toLocaleDateString(locale === "fr" ? "fr-FR" : "en-GB", {
    day: "numeric",
    month: "short",
    ...(sameYear ? {} : { year: "numeric" }),
  });
  return { kind: "date", text };
}

/** Long date and time, e.g. « mardi 8 décembre 2026 à 10:05 ». */
export function longDate(createdAt: string, locale: Locale): string {
  const date = new Date(createdAt);
  if (Number.isNaN(date.getTime())) return createdAt;
  return date.toLocaleString(locale === "fr" ? "fr-FR" : "en-GB", {
    weekday: "long",
    day: "numeric",
    month: "long",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

/** `2820` → `47 min`, `3900` → `1 h 05`, `42` → `42 s`. */
export function durationLabel(seconds: number): string {
  const total = Number.isFinite(seconds) && seconds > 0 ? Math.round(seconds) : 0;
  if (total < 60) return `${total} s`;
  const minutes = Math.round(total / 60);
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  return h === 0 ? `${m} min` : `${h} h ${String(m).padStart(2, "0")}`;
}

/** `75.9` → `01:15`, `3725` → `1:02:05`. */
export function clock(seconds: number): string {
  const total = Number.isFinite(seconds) && seconds > 0 ? Math.floor(seconds) : 0;
  const h = Math.floor(total / 3600);
  const m = Math.floor(total / 60) % 60;
  const s = total % 60;
  const mm = String(m).padStart(2, "0");
  const ss = String(s).padStart(2, "0");
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

export interface TextPart {
  text: string;
  hit: boolean;
}

/** Splits `text` on highlight ranges (code-point offsets from `ta-store`). */
export function highlightParts(text: string, highlights: readonly Highlight[]): TextPart[] {
  const chars = Array.from(text);
  const parts: TextPart[] = [];
  let at = 0;
  const sorted = [...highlights].sort((a, b) => a.start - b.start);
  for (const { start, end } of sorted) {
    const s = Math.max(at, Math.min(start, chars.length));
    const e = Math.max(s, Math.min(end, chars.length));
    if (s > at) parts.push({ text: chars.slice(at, s).join(""), hit: false });
    if (e > s) parts.push({ text: chars.slice(s, e).join(""), hit: true });
    at = e;
  }
  if (at < chars.length) parts.push({ text: chars.slice(at).join(""), hit: false });
  return parts;
}

/** Lower case without accents (« Réunion » → « reunion »), code point per code point. */
export function fold(text: string): string {
  return Array.from(text)
    .map((c) => c.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase().charAt(0) || c)
    .join("");
}

/**
 * Accent-insensitive prefix search of `terms` in `text` (the mock's stand-in
 * for FTS5): every term must start a word. Returns the highlighted ranges, or
 * `null` when a term is missing.
 */
export function matchTerms(text: string, terms: readonly string[]): Highlight[] | null {
  const folded = Array.from(fold(text));
  const isWordChar = (c: string | undefined) => c !== undefined && /[\p{L}\p{N}]/u.test(c);
  const out: Highlight[] = [];
  for (const term of terms.map(fold).filter((t) => t.length > 0)) {
    const t = Array.from(term);
    let found = false;
    for (let i = 0; i + t.length <= folded.length; i++) {
      if (isWordChar(folded[i - 1])) continue;
      if (t.every((c, k) => folded[i + k] === c)) {
        let end = i + t.length;
        while (isWordChar(folded[end])) end++;
        out.push({ start: i, end });
        found = true;
      }
    }
    if (!found) return null;
  }
  return out.sort((a, b) => a.start - b.start);
}

/** Words of a search box (punctuation-only words dropped). */
export function searchTerms(input: string): string[] {
  return input
    .split(/\s+/)
    .map((w) => w.replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, ""))
    .filter((w) => w.length > 0);
}

/** Display name of a speaker: the given name, else its label. */
export function speakerName(transcript: Transcript, id: SpeakerId | null): string | null {
  if (id === null) return null;
  const s = transcript.speakers.find((sp) => sp.id === id);
  if (!s) return null;
  const name = (s.name ?? s.label).trim();
  return name || null;
}

/** Displayed text of a segment: the cleaned layer (verbatim without edits). */
export function segmentText(segment: Segment): string {
  return cleanText(segment.words, segment.edits);
}

export interface TranscriptLine {
  key: string;
  speaker: string | null;
  /** Index of the speaker in order of appearance (colour), `null` without speaker. */
  tone: number | null;
  t0: number | null;
  text: string;
  /** Same speaker as the previous line: the name is not repeated. */
  continued: boolean;
}

/** Lines of the transcript view: non-empty segments with speaker and time. */
export function transcriptLines(transcript: Transcript): TranscriptLine[] {
  const order: SpeakerId[] = [];
  const lines: TranscriptLine[] = [];
  let previous: SpeakerId | null | undefined;
  for (const seg of transcript.segments) {
    const text = segmentText(seg).trim();
    if (!text) continue;
    const name = speakerName(transcript, seg.speaker);
    let tone: number | null = null;
    if (seg.speaker !== null && name) {
      if (!order.includes(seg.speaker)) order.push(seg.speaker);
      tone = order.indexOf(seg.speaker);
    }
    lines.push({
      key: `${seg.id}-${lines.length}`,
      speaker: name,
      tone,
      t0: seg.words[0]?.t0 ?? null,
      text,
      continued: name !== null && previous === seg.speaker,
    });
    previous = seg.speaker;
  }
  return lines;
}

/** Speakers in order of appearance, for the « Camille, Yanis et 1 autre » line. */
export function speakerNames(transcript: Transcript): string[] {
  const names: string[] = [];
  for (const line of transcriptLines(transcript)) {
    if (line.speaker && !names.includes(line.speaker)) names.push(line.speaker);
  }
  return names;
}
