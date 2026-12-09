import { describe, expect, it } from "vitest";
import type { Segment, Transcript } from "@/types/core";
import { createMockLibrary } from "./libraryMock";
import {
  clock,
  dayLabel,
  durationLabel,
  fold,
  highlightParts,
  matchTerms,
  searchTerms,
  speakerNames,
  transcriptLines,
} from "./libraryView";
import { hrefOfTranscript, screenFromHash, transcriptIdFromHash } from "./routes";

function seg(id: number, speaker: number | null, text: string, t0 = 0): Segment {
  const words = text.split(" ").map((w, i) => ({ text: w, t0: t0 + i, t1: t0 + i + 0.5, confidence: null, lang: null }));
  return { id, rev: 1, state: "sealed", track: "mic", speaker, words, stable_len: words.length, edits: [] };
}

const transcript: Transcript = {
  id: "t",
  title: "Point",
  source: { kind: "meeting" },
  created_at: "2026-12-08T10:00:00Z",
  duration: 60,
  profile: { kind: "fr_en_mixed" },
  speakers: [
    { id: 1, label: "Intervenant 1", name: "Camille", track: null },
    { id: 2, label: "Intervenant 2", name: null, track: null },
  ],
  segments: [
    { ...seg(1, 1, "bon euh on y va", 0), edits: [{ op: "delete", span: { start: 1, end: 2 }, reason: "filler" }] },
    seg(2, 1, "et ensuite", 5),
    seg(3, 2, "d'accord", 9),
    seg(4, null, "", 12),
  ],
  chapters: [],
  summary: null,
};

describe("dates and durations", () => {
  const now = new Date(2026, 11, 9, 15, 0);
  it("labels today, yesterday and other days", () => {
    expect(dayLabel(new Date(2026, 11, 9, 8, 0).toISOString(), now, "fr")).toEqual({ kind: "today" });
    expect(dayLabel(new Date(2026, 11, 8, 23, 0).toISOString(), now, "fr")).toEqual({ kind: "yesterday" });
    const older = dayLabel(new Date(2026, 11, 4, 9, 0).toISOString(), now, "fr");
    expect(older.kind).toBe("date");
    expect(older.kind === "date" && older.text).toMatch(/4 déc/);
    const lastYear = dayLabel(new Date(2025, 5, 1).toISOString(), now, "en");
    expect(lastYear.kind === "date" && lastYear.text).toMatch(/2025/);
    expect(dayLabel("hier", now, "fr")).toEqual({ kind: "date", text: "hier" });
  });
  it("formats durations and clocks", () => {
    expect(durationLabel(42)).toBe("42 s");
    expect(durationLabel(2830)).toBe("47 min");
    expect(durationLabel(3900)).toBe("1 h 05");
    expect(durationLabel(Number.NaN)).toBe("0 s");
    expect(clock(75.9)).toBe("01:15");
    expect(clock(3725)).toBe("1:02:05");
  });
});

describe("highlights", () => {
  it("splits on code-point ranges", () => {
    expect(highlightParts("…l'été 😀 café", [{ start: 3, end: 6 }, { start: 9, end: 13 }])).toEqual([
      { text: "…l'", hit: false },
      { text: "été", hit: true },
      { text: " 😀 ", hit: false },
      { text: "café", hit: true },
    ]);
    expect(highlightParts("abc", [{ start: 2, end: 99 }])).toEqual([
      { text: "ab", hit: false },
      { text: "c", hit: true },
    ]);
  });
  it("matches word prefixes without accents", () => {
    expect(fold("Réunion ÉTÉ")).toBe("reunion ete");
    const text = "Réunion de démo à l'hôtel";
    const h = matchTerms(text, ["reu", "HOTEL"]);
    expect(h).not.toBeNull();
    const parts = highlightParts(text, h ?? []).filter((p) => p.hit).map((p) => p.text);
    expect(parts).toEqual(["Réunion", "hôtel"]);
    expect(matchTerms(text, ["union"])).toBeNull();
    expect(searchTerms("  « réunion »  -  budget, ")).toEqual(["réunion", "budget"]);
  });
});

describe("transcript lines", () => {
  it("uses the cleaned layer, names and colours by appearance", () => {
    const lines = transcriptLines(transcript);
    expect(lines.map((l) => l.text)).toEqual(["bon on y va", "et ensuite", "d'accord"]);
    expect(lines.map((l) => l.speaker)).toEqual(["Camille", "Camille", "Intervenant 2"]);
    expect(lines.map((l) => l.tone)).toEqual([0, 0, 1]);
    expect(lines.map((l) => l.continued)).toEqual([false, true, false]);
    expect(lines[2]?.t0).toBe(9);
    expect(speakerNames(transcript)).toEqual(["Camille", "Intervenant 2"]);
  });
});

describe("routes", () => {
  it("round-trips transcript ids", () => {
    const href = hrefOfTranscript("tr-1/é");
    expect(screenFromHash(href)).toBe("summary");
    expect(transcriptIdFromHash(href)).toBe("tr-1/é");
    expect(transcriptIdFromHash("#summary")).toBeNull();
    expect(transcriptIdFromHash("#/summary/abc")).toBe("abc");
    expect(transcriptIdFromHash("#library")).toBeNull();
  });
});

describe("browser mock", () => {
  it("lists, filters, searches, renames and deletes demo items", async () => {
    const lib = createMockLibrary();
    const changes: string[] = [];
    await lib.onChanged((c) => changes.push(`${c.kind}:${c.id}`));
    const page = await lib.list();
    expect(page.total).toBe(4);
    expect(page.counts).toEqual({ all: 4, dictation: 2, import: 1, meeting: 1 });
    expect((await lib.list({ origin: "dictation" })).items.every((i) => i.origin === "dictation")).toBe(true);
    expect((await lib.list({ limit: 3 })).items).toHaveLength(3);

    const results = await lib.search({ text: "reunion mardi" });
    expect(results.map((r) => r.item.id)).toEqual(["demo-meeting"]);
    const hit = results[0]?.hits[0];
    expect(hit && highlightParts(hit.snippet, hit.highlights).find((p) => p.hit)?.text).toBe("réunion");
    expect(await lib.search({ text: "ete" })).toHaveLength(1);
    expect(await lib.search({ text: " " })).toEqual([]);

    await lib.rename("demo-import", "  Nouveau titre ");
    expect((await lib.get("demo-import"))?.item.title).toBe("Nouveau titre");
    await expect(lib.rename("demo-import", " ")).rejects.toBeTruthy();
    expect((await lib.remove("demo-dictation")).deleted).toBe(true);
    expect((await lib.remove("demo-dictation")).deleted).toBe(false);
    expect(await lib.get("demo-dictation")).toBeNull();
    expect(changes).toEqual(["renamed:demo-import", "deleted:demo-dictation"]);
  });
});
