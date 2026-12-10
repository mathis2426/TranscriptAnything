import { describe, expect, it } from "vitest";
import {
  NAV_IDS,
  SCREEN_IDS,
  hrefOf,
  hrefOfProject,
  hrefOfTranscriptAt,
  navFor,
  parentOf,
  projectIdFromHash,
  screenFromHash,
  transcriptIdFromHash,
  transcriptQueryFromHash,
} from "./routes";

describe("screenFromHash", () => {
  it("opens the home screen by default", () => {
    expect(screenFromHash("")).toBe("home");
    expect(screenFromHash("#")).toBe("home");
    expect(screenFromHash("#unknown")).toBe("home");
  });

  it("keeps the historical hashes working", () => {
    for (const id of ["library", "meeting", "dictation", "import", "models", "settings"]) {
      expect(screenFromHash(`#${id}`)).toBe(id);
    }
  });

  it("accepts a leading slash and ignores what follows the id", () => {
    expect(screenFromHash("#/models")).toBe("models");
    expect(screenFromHash("#dictation?x=1")).toBe("dictation");
    expect(screenFromHash("#summary/1")).toBe("summary");
  });

  it("round-trips every screen through its href", () => {
    for (const id of SCREEN_IDS) expect(screenFromHash(hrefOf(id))).toBe(id);
  });
});

describe("navigation tree", () => {
  it("has four sidebar entries", () => {
    expect(NAV_IDS).toEqual(["home", "projects", "library", "settings"]);
  });

  it("puts every screen under a sidebar entry", () => {
    expect(navFor("home")).toBe("home");
    expect(navFor("meeting")).toBe("home");
    expect(navFor("dictation")).toBe("home");
    expect(navFor("import")).toBe("home");
    expect(navFor("library")).toBe("library");
    expect(navFor("summary")).toBe("library");
    expect(navFor("settings")).toBe("settings");
    expect(navFor("models")).toBe("settings");
    for (const id of SCREEN_IDS) expect(NAV_IDS).toContain(navFor(id));
  });

  it("gives sub-screens a back target and sidebar entries none", () => {
    expect(parentOf("models")).toBe("settings");
    expect(parentOf("dictation")).toBe("home");
    expect(parentOf("summary")).toBe("library");
    for (const id of NAV_IDS) expect(parentOf(id)).toBeNull();
  });
});

describe("projects and timed links", () => {
  it("hangs a project under « Projets »", () => {
    expect(navFor("project")).toBe("projects");
    expect(parentOf("project")).toBe("projects");
    expect(screenFromHash(hrefOfProject("pj 1"))).toBe("project");
    expect(projectIdFromHash(hrefOfProject("pj 1"))).toBe("pj 1");
    expect(projectIdFromHash("#projects")).toBeNull();
  });

  it("opens a transcript at a time or on a tab", () => {
    const href = hrefOfTranscriptAt("tr-1", { t: 754.6, tab: "transcript" });
    expect(href).toBe("#summary/tr-1?tab=transcript&t=754");
    expect(screenFromHash(href)).toBe("summary");
    expect(transcriptIdFromHash(href)).toBe("tr-1");
    expect(transcriptQueryFromHash(href)).toEqual({ t: 754, tab: "transcript" });
    expect(transcriptQueryFromHash("#summary/tr-1")).toEqual({ t: null, tab: null });
    expect(transcriptQueryFromHash("#summary/tr-1?t=-3&tab=x")).toEqual({ t: null, tab: null });
    expect(hrefOfTranscriptAt("tr-1", {})).toBe("#summary/tr-1");
  });
});
