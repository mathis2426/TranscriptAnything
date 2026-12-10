// The course sheet rendered to HTML (no DOM needed): the sections of the
// mockup in order, the levels, the checklist ticks, the concept map.

import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { translate } from "@/i18n/messages";
import { uiDesignCourse } from "@/lib/projectsDemo";
import type { ProjectSource } from "@/types/projects";
import { emptyPrefs } from "@/types/projects";

vi.mock("@/lib/preferences", () => ({
  useT: () => (key: Parameters<typeof translate>[1], vars?: Record<string, string | number>) =>
    translate("fr", key, vars),
  usePreferences: () => ({ locale: "fr" }),
}));
vi.mock("@/lib/projectsApi", () => ({
  projectsApi: {
    frame: vi.fn(() => Promise.resolve(null)),
    setLevel: vi.fn(),
    setChecked: vi.fn(),
    changeFigure: vi.fn(),
    removeFigure: vi.fn(),
  },
}));

const { CourseView } = await import("./CourseView");
const { ConceptMap } = await import("./ConceptMap");
const { tierName } = await import("./ModelPicker");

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
const sources = [source("a", "The Psychology of Premium Apps"), source("b", "Every UI/UX Concept")];
const course = uiDesignCourse("a", "b");

function render(prefs = emptyPrefs): string {
  return renderToStaticMarkup(
    <CourseView projectId="p" course={course} prefs={prefs} sources={sources} onPrefs={() => undefined} />,
  );
}

describe("CourseView", () => {
  it("shows the sections of the sheet in order", () => {
    const html = render();
    const order = [
      "En 30 secondes",
      "Carte des notions",
      "Le soin des erreurs",
      "Une interface qui s&#x27;explique",
      "Régler espace",
      "Ce que les sources disent ensemble",
      "Checklist pour passer à l&#x27;action",
      "The Psychology of Premium Apps</b>",
    ];
    const at = order.map((s) => html.indexOf(s));
    expect(at.every((i) => i >= 0)).toBe(true);
    expect([...at].sort((x, y) => x - y)).toEqual(at);
    expect(html).toContain("<b>premium</b>");
    expect(html).toContain("Dit par les 2 sources");
    expect(html).toContain("★ Essentiel");
    expect(html).toContain("À appliquer");
    expect(html).toContain("<details");
    expect(html).toContain("À éviter");
    expect(html).toContain("▶ 6:28");
    expect(html).toContain(">changer<");
    expect(html).toContain("10 min.");
  });

  it("keeps the « Bon à savoir » chapters compact", () => {
    const html = render();
    const bonus = html.slice(html.indexOf("Régler espace"), html.indexOf("Ce que les sources"));
    expect(bonus).toContain("Bon à savoir");
    expect(bonus).not.toContain("À appliquer");
    expect(bonus).toContain("text-sm");
  });

  it("follows the user's levels, ticks and images", () => {
    const html = render({
      ...emptyPrefs,
      levels: { erreurs: "bonus" },
      checked: ["etats"],
      figures: { erreurs: { kind: "removed" } },
    });
    expect(html.indexOf("Une interface qui")).toBeLessThan(html.indexOf("Le soin des erreurs"));
    expect(html).not.toContain(">changer<");
    expect((html.match(/checked=""/g) ?? []).length).toBe(1);
  });
});

describe("ConceptMap", () => {
  it("draws the notions with theme colours", () => {
    const html = renderToStaticMarkup(<ConceptMap map={course.map} label="Carte des notions" />);
    expect(html).toContain("Qualité perçue");
    expect(html).toContain("Gestion des erreurs ★");
    expect(html).toContain("fill-amber-soft");
    expect(html).toContain("fill-primary");
    expect(html).not.toMatch(/fill="#/);
  });
});

describe("ModelPicker", () => {
  it("names the tiers by size", () => {
    expect(tierName({ label: "Équilibré", name: "Qwen3.5 4B (GGUF Q4_K_M)" })).toBe("Équilibré (4B)");
    expect(tierName({ label: "Rapide", name: "Petit modèle" })).toBe("Rapide");
  });
});
