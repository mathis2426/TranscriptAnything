// Pure helpers of the course sheet (« Synthèse » tab): order and level of
// the chapters with the user's choices, `**bold**` text, source chips,
// reading time and the deterministic layout of the concept map.

import { anchorLabel } from "@/lib/projectView";
import type {
  Chapter,
  ConceptMap,
  Course,
  Figure,
  Level,
  ProjectPrefs,
  ProjectSource,
  SourceRef,
} from "@/types/projects";

export const LEVELS: readonly Level[] = ["essential", "important", "bonus"];

const RANK: Record<Level, number> = { essential: 0, important: 1, bonus: 2 };

export function levelOf(chapter: Chapter, prefs: ProjectPrefs): Level {
  return prefs.levels[chapter.id] ?? chapter.level;
}

/** Chapters by level (user's choice first), the generated order within. */
export function orderedChapters(course: Course, prefs: ProjectPrefs): { chapter: Chapter; level: Level }[] {
  return course.chapters
    .map((chapter, i) => ({ chapter, level: levelOf(chapter, prefs), i }))
    .sort((a, b) => RANK[a.level] - RANK[b.level] || a.i - b.i)
    .map(({ chapter, level }) => ({ chapter, level }));
}

/** The level after a click on the badge, and what to store (`null`: back
 * to the generated level). */
export function nextLevel(chapter: Chapter, prefs: ProjectPrefs): { level: Level; stored: Level | null } {
  const current = levelOf(chapter, prefs);
  const level = LEVELS[(RANK[current] + 1) % LEVELS.length] ?? "important";
  return { level, stored: level === chapter.level ? null : level };
}

/** The image of a chapter: the user's choice, else the generated one. */
export function figureOf(chapter: Chapter, prefs: ProjectPrefs): Figure | null {
  const choice = prefs.figures[chapter.id];
  if (choice?.kind === "removed") return null;
  if (choice?.kind === "at") return { source_id: choice.source_id, t: choice.t, file: choice.file };
  return chapter.figure ?? null;
}

export interface Span {
  text: string;
  bold: boolean;
}

/** `Le **contraste** compte` → spans; an unclosed `**` stays as text. */
export function spans(text: string): Span[] {
  const out: Span[] = [];
  const parts = text.split("**");
  const closed = parts.length % 2 === 1;
  parts.forEach((part, i) => {
    const bold = i % 2 === 1 && (closed || i < parts.length - 1);
    const value = i % 2 === 1 && !bold ? `**${part}` : part;
    if (value) out.push({ text: value, bold });
  });
  return out;
}

export function plain(text: string): string {
  return text.replaceAll("**", "");
}

/** « Dit par les 2 sources », or the source (and moment) of a chapter. */
export function saidBy(
  chapter: Chapter,
  sources: readonly ProjectSource[],
): { kind: "many"; count: number } | { kind: "one"; label: string } | null {
  if (chapter.source_ids.length >= 2) return { kind: "many", count: chapter.source_ids.length };
  const ref = chapter.refs[0];
  const id = ref?.source_id ?? chapter.source_ids[0];
  const source = sources.find((s) => s.id === id);
  if (!source) return null;
  const title = shortTitle(source.title, 34);
  const at = anchorLabel(ref?.anchor);
  return { kind: "one", label: at ? `${title} · ${at}` : title };
}

export function shortTitle(title: string, max: number): string {
  const chars = [...title];
  return chars.length > max ? `${chars.slice(0, max - 1).join("").trimEnd()}…` : title;
}

export interface Chip {
  ref: SourceRef;
  label: string;
  /** A moment of a video: shown with ▶. */
  play: boolean;
}

/** Chips of a chapter: the first of each source names it, the next ones
 * only give the moment (« ▶ Premium Apps 3:07 », « ▶ 6:28 »). */
export function chips(refs: readonly SourceRef[], sources: readonly ProjectSource[], max = 22): Chip[] {
  const named = new Set<string>();
  return refs.map((ref) => {
    const source = sources.find((s) => s.id === ref.source_id);
    const at = anchorLabel(ref.anchor);
    const play = ref.anchor?.kind === "time";
    const first = !named.has(ref.source_id);
    named.add(ref.source_id);
    const title = shortTitle(source?.title ?? "?", max);
    const label = first || !at ? (at ? `${title} ${at}` : title) : at;
    return { ref, label: play ? `▶ ${label}` : label, play };
  });
}

/** Minutes to read the sheet (200 words a minute), at least 1. */
export function readingMinutes(course: Course): number {
  const texts = [
    ...course.tldr,
    course.together,
    ...course.checklist.map((c) => c.text),
    ...course.chapters.flatMap((c) => [c.takeaway, c.principle, c.example, ...c.actions, ...c.details]),
  ];
  const words = texts.join(" ").split(/\s+/).filter(Boolean).length;
  return Math.max(1, Math.round(words / 200));
}

/** `10 min` from seconds. */
export function durationLabel(seconds: number | null | undefined): string | null {
  if (!seconds || seconds <= 0) return null;
  return `${Math.max(1, Math.round(seconds / 60))} min`;
}

// --- Concept map -------------------------------------------------------------

export interface MapNode {
  label: string;
  x: number;
  y: number;
  w: number;
  h: number;
  essential: boolean;
  /** Font size: smaller for long labels, so that they fit. */
  size: number;
}

export interface MapLeaf {
  label: string;
  x: number;
  y: number;
  anchor: "start" | "end";
}

export interface MapLayout {
  width: number;
  height: number;
  center: MapNode;
  notions: MapNode[];
  leaves: MapLeaf[];
  /** Lines: [x1, y1, x2, y2]. */
  lines: [number, number, number, number][];
}

const WIDTH = 860;
const ROW = 115;
const LEAF_GAP = 26;
const CENTER_MAX = 220;
const NOTION_MAX = 190;
/** Average width of a 12 px character. */
const LEAF_CHAR = 6;

/** Width and font size of a node: the label fits, shrunk down to 11 px. */
function fit(label: string, size: number, min: number, max: number): { w: number; size: number } {
  const chars = [...label].length;
  const fitted = Math.max(11, Math.min(size, (max - 36) / (chars * 0.5)));
  const w = Math.round(Math.min(max, Math.max(min, chars * fitted * 0.5 + 36)));
  return { w, size: Math.round(fitted * 10) / 10 };
}

/** Center in the middle, the notions in two columns (essentials first, on
 * the left), their secondary notions outside. Same data, same drawing. */
export function layoutMap(map: ConceptMap, maxNotions = 6, maxLeaves = 3): MapLayout {
  const notions = [...map.notions]
    .map((n, i) => ({ n, i }))
    .sort((a, b) => Number(b.n.essential) - Number(a.n.essential) || a.i - b.i)
    .slice(0, maxNotions)
    .map(({ n }) => n);
  const leftCount = Math.ceil(notions.length / 2);
  const columns = [notions.slice(0, leftCount), notions.slice(leftCount)];
  const rows = Math.max(1, ...columns.map((c) => c.length));
  const height = Math.max(230, rows * ROW);
  const centerLabel = shortTitle(map.center || "—", 24);
  const c = fit(centerLabel, 17, 150, CENTER_MAX);
  const center: MapNode = {
    label: centerLabel,
    x: WIDTH / 2,
    y: height / 2,
    w: c.w,
    h: 54,
    essential: false,
    size: c.size,
  };
  const out: MapLayout = { width: WIDTH, height, center, notions: [], leaves: [], lines: [] };
  columns.forEach((column, side) => {
    // Never under the center node, whatever the widths.
    const offset = center.w / 2 + 16 + NOTION_MAX / 2;
    const x = side === 0 ? WIDTH / 2 - offset : WIDTH / 2 + offset;
    column.forEach((n, i) => {
      const y = height / 2 + (i - (column.length - 1) / 2) * ROW;
      const label = shortTitle(n.essential ? `${n.label} ★` : n.label, 22);
      const { w, size } = fit(label, n.essential ? 15 : 14, 120, NOTION_MAX);
      const h = n.essential ? 44 : 40;
      out.notions.push({ label, x, y, w, h, essential: n.essential, size });
      out.lines.push([center.x, center.y, x, y]);
      const leaves = n.children.slice(0, maxLeaves);
      leaves.forEach((leaf, j) => {
        const ly = y + (j - (leaves.length - 1) / 2) * LEAF_GAP;
        const edge = side === 0 ? x - w / 2 : x + w / 2;
        const lx = side === 0 ? edge - 16 : edge + 16;
        const room = side === 0 ? lx - 4 : WIDTH - lx - 4;
        const chars = Math.max(6, Math.floor(room / LEAF_CHAR));
        out.leaves.push({ label: shortTitle(leaf, chars), x: lx, y: ly, anchor: side === 0 ? "end" : "start" });
        out.lines.push([edge, y, side === 0 ? lx + 4 : lx - 4, ly - 4]);
      });
    });
  });
  return out;
}
