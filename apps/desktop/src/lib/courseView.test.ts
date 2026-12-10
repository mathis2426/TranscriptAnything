import { describe, expect, it } from "vitest";
import { uiDesignCourse } from "@/lib/projectsDemo";
import type { ProjectPrefs, ProjectSource } from "@/types/projects";
import { emptyPrefs } from "@/types/projects";
import {
  chips,
  durationLabel,
  figureOf,
  layoutMap,
  nextLevel,
  orderedChapters,
  readingMinutes,
  saidBy,
  spans,
} from "./courseView";

const source = (id: string, title: string): ProjectSource => ({
  id,
  project_id: "p",
  input: { kind: "youtube", url: `https://www.youtube.com/watch?v=${id}` },
  title,
  status: "ready",
  error: null,
  transcript_id: `tr-${id}`,
  document_id: null,
  has_themes: true,
  added_ms: 0,
});

const sources = [source("a", "The Psychology of Premium Apps"), source("b", "Every UI/UX Concept Explained")];
const course = uiDesignCourse("a", "b");

describe("course sheet", () => {
  it("orders the chapters by level, the user's choice first", () => {
    expect(orderedChapters(course, emptyPrefs).map((c) => c.chapter.id)).toEqual([
      "erreurs",
      "signifiants",
      "reglages",
    ]);
    const prefs: ProjectPrefs = { ...emptyPrefs, levels: { erreurs: "bonus", reglages: "essential" } };
    expect(orderedChapters(course, prefs).map((c) => [c.chapter.id, c.level])).toEqual([
      ["reglages", "essential"],
      ["signifiants", "important"],
      ["erreurs", "bonus"],
    ]);
  });

  it("cycles the level with one click, back to the generated one", () => {
    const ch = course.chapters[0]!;
    expect(nextLevel(ch, emptyPrefs)).toEqual({ level: "important", stored: "important" });
    const bonus: ProjectPrefs = { ...emptyPrefs, levels: { erreurs: "bonus" } };
    expect(nextLevel(ch, bonus)).toEqual({ level: "essential", stored: null });
  });

  it("keeps or removes the image of a chapter", () => {
    const ch = course.chapters[0]!;
    expect(figureOf(ch, emptyPrefs)?.t).toBe(388);
    expect(figureOf(ch, { ...emptyPrefs, figures: { erreurs: { kind: "removed" } } })).toBeNull();
    const at = { kind: "at" as const, source_id: "a", t: 187, file: "a-187.jpg" };
    expect(figureOf(ch, { ...emptyPrefs, figures: { erreurs: at } })).toEqual({
      source_id: "a",
      t: 187,
      file: "a-187.jpg",
    });
  });

  it("reads **bold** and leaves an unclosed mark as text", () => {
    expect(spans("Le **contraste** compte")).toEqual([
      { text: "Le ", bold: false },
      { text: "contraste", bold: true },
      { text: " compte", bold: false },
    ]);
    expect(spans("a **b")).toEqual([
      { text: "a ", bold: false },
      { text: "**b", bold: false },
    ]);
  });

  it("names a source once in the chips, then only the moments", () => {
    const labels = chips(course.chapters[0]!.refs, sources).map((c) => c.label);
    expect(labels).toEqual([
      "▶ The Psychology of Pre… 3:07",
      "▶ 6:28",
      "▶ 9:08",
      "▶ Every UI/UX Concept E… 6:42",
    ]);
    const doc: ProjectSource = { ...source("d", "Charte"), input: { kind: "document", path: "/c.pdf" } };
    const [chip] = chips([{ source_id: "d", anchor: { kind: "page", page: 3 } }], [doc]);
    expect(chip).toMatchObject({ label: "Charte p. 3", play: false });
  });

  it("says who said it", () => {
    expect(saidBy(course.chapters[0]!, sources)).toEqual({ kind: "many", count: 2 });
    expect(saidBy(course.chapters[1]!, sources)).toEqual({
      kind: "one",
      label: "Every UI/UX Concept Explained · 0:00",
    });
  });

  it("estimates the reading time and the durations", () => {
    expect(readingMinutes(course)).toBeGreaterThanOrEqual(1);
    expect(readingMinutes(course)).toBeLessThanOrEqual(5);
    expect(durationLabel(612)).toBe("10 min");
    expect(durationLabel(null)).toBeNull();
  });
});

describe("concept map layout", () => {
  it("is deterministic, essentials on the left, nothing under the center", () => {
    const a = layoutMap(course.map);
    expect(layoutMap(course.map)).toEqual(a);
    expect(a.notions.map((n) => n.label)).toEqual([
      "Gestion des erreurs ★",
      "Signifiants ★",
      "Lisibilité",
      "Couleurs & contraste",
    ]);
    const [left, , right] = a.notions;
    expect(left!.x).toBeLessThan(a.center.x);
    expect(right!.x).toBeGreaterThan(a.center.x);
    for (const n of a.notions) {
      expect(Math.abs(n.x - a.center.x)).toBeGreaterThanOrEqual(n.w / 2 + a.center.w / 2);
    }
    // Every secondary notion stays inside the drawing.
    expect(a.leaves).toHaveLength(5);
    for (const l of a.leaves) {
      expect(l.x).toBeGreaterThan(0);
      expect(l.x).toBeLessThan(a.width);
      expect(l.y).toBeGreaterThan(0);
      expect(l.y).toBeLessThan(a.height);
    }
    // 4 notion lines + 5 leaf lines.
    expect(a.lines).toHaveLength(9);
  });

  it("caps the notions and shrinks long labels", () => {
    const many = {
      center: "Un centre au titre vraiment très long pour la carte",
      notions: Array.from({ length: 9 }, (_, i) => ({
        label: `Notion numéro ${i} avec un nom long`,
        essential: i === 8,
        children: ["Une notion secondaire au nom interminable", "b", "c", "d"],
      })),
    };
    const l = layoutMap(many);
    expect(l.notions).toHaveLength(6);
    expect(l.notions[0]!.essential).toBe(true);
    expect(l.leaves).toHaveLength(18);
    expect(l.center.label.endsWith("…")).toBe(true);
    for (const n of l.notions) expect(n.size).toBeGreaterThanOrEqual(11);
    expect(l.height).toBeGreaterThanOrEqual(3 * 115);
  });
});
