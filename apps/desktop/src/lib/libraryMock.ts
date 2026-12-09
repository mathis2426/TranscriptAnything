// Browser-only stand-in for the library commands: a few demo transcripts
// kept in memory (rename and delete work until the page is reloaded), a
// simple accent-insensitive search and a plain-text export downloaded by the
// browser. Never touches the network. The Tauri app uses `ta-store`.

import type { Segment, SourceKind, Speaker, Summary, Transcript } from "@/types/core";
import {
  EXPORT_EXTENSION,
  type ExportFormat,
  type Highlight,
  type LibraryChange,
  type LibraryItem,
  type LibrarySettings,
  type ListQuery,
  type Origin,
  type Page,
  type SearchResult,
  type StoredTranscript,
} from "@/types/library";
import type { LibraryApi } from "./libraryApi";
import { clock, matchTerms, searchTerms, segmentText, speakerName } from "./libraryView";

const HOUR_MS = 3_600_000;

function segment(id: number, speaker: number | null, t0: number, text: string): Segment {
  const words = text.split(" ").map((w, i) => ({
    text: w,
    t0: t0 + i * 0.4,
    t1: t0 + i * 0.4 + 0.3,
    confidence: null,
    lang: null,
  }));
  return { id, rev: 1, state: "sealed", track: "mic", speaker, words, stable_len: words.length, edits: [] };
}

function speaker(id: number, name: string | null): Speaker {
  return { id, label: `Intervenant ${id}`, name, track: null };
}

interface Demo {
  transcript: Transcript;
  origin: Origin;
}

function demo(
  id: string,
  title: string,
  hoursAgo: number,
  duration: number,
  source: SourceKind,
  origin: Origin,
  segments: Segment[],
  extra: { speakers?: Speaker[]; summary?: Summary; chapters?: Transcript["chapters"] } = {},
): Demo {
  return {
    origin,
    transcript: {
      id,
      title,
      source,
      created_at: new Date(Date.now() - hoursAgo * HOUR_MS).toISOString(),
      duration,
      profile: { kind: "fr_en_mixed" },
      speakers: extra.speakers ?? [],
      segments,
      chapters: extra.chapters ?? [],
      summary: extra.summary ?? null,
    },
  };
}

export function demoTranscripts(): Demo[] {
  return [
    demo(
      "demo-meeting",
      "Point hebdo produit",
      1,
      2820,
      { kind: "meeting" },
      "meeting",
      [
        segment(
          1,
          1,
          0,
          "Bon, côté roadmap, on doit push la feature d'export avant la deadline du 15. Yanis, tu peux me confirmer que le build Windows est prêt ?",
        ),
        segment(2, 2, 9, "Oui, la release candidate passe tous les tests. On se revoit mardi pour la démo."),
        segment(
          3,
          3,
          16,
          "Pour le budget, je propose qu'on garde l'enveloppe actuelle et qu'on revoie le scope avec le board en fin de mois.",
        ),
        segment(4, 1, 25, "Parfait, je note la réunion de mardi."),
      ],
      {
        speakers: [speaker(1, "Camille"), speaker(2, "Yanis"), speaker(3, null)],
        summary: {
          overview:
            "L'export sort avant le 15 décembre. Le build Windows est prêt, la démo est déplacée à mardi. Le budget ne change pas.",
          key_points: ["La release candidate passe tous les tests."],
          decisions: ["Sortie de l'export avant le 15 décembre.", "Enveloppe budgétaire actuelle conservée."],
          actions: [
            { what: "Pousser la feature d'export", owner: "Camille", due: "15 déc.", t: 0 },
            { what: "Présenter la démo du build Windows", owner: "Yanis", due: "mardi", t: 9 },
          ],
          open_questions: ["Quels chiffres déclencheront la révision du périmètre ?"],
        },
      },
    ),
    demo("demo-dictation", "Rappeler l'hôtel pour confirmer la réservation", 3, 18, { kind: "dictation" }, "dictation", [
      segment(1, null, 0, "Rappeler l'hôtel pour confirmer la réservation du séminaire, et demander une salle avec un vidéoprojecteur."),
    ]),
    demo(
      "demo-import",
      "Tutoriel — Diarisation en local",
      30,
      734,
      { kind: "url", url: "https://www.youtube.com/watch?v=demo" },
      "import",
      [
        segment(1, null, 0, "Dans ce tutoriel, on va voir comment séparer les locuteurs d'un enregistrement sans envoyer l'audio dans le cloud."),
        segment(2, null, 12, "La diarisation tourne entièrement sur le processeur, en quelques secondes pour une réunion d'une heure."),
      ],
      { chapters: [{ title: "Introduction", t0: 0, t1: 12 }, { title: "Démonstration", t0: 12, t1: 734 }] },
    ),
    demo("demo-dictation-2", "Idées pour l'été", 26 * 4, 41, { kind: "dictation" }, "dictation", [
      segment(1, null, 0, "Idées pour l'été : organiser un atelier sur l'export Markdown et préparer la bêta publique."),
    ]),
  ];
}

function itemOf({ transcript: t, origin }: Demo): LibraryItem {
  const text = t.segments.map(segmentText).join(" ");
  return {
    id: t.id,
    title: t.title,
    origin,
    source: t.source,
    created_at: t.created_at,
    duration: t.duration,
    profile: t.profile,
    segment_count: t.segments.length,
    speaker_count: t.speakers.length,
    has_summary: t.summary !== null,
    has_audio: false,
    preview: text.length > 200 ? `${text.slice(0, 199).trimEnd()}…` : text,
  };
}

const SNIPPET_CHARS = 90;

/** Window of the text around the first highlight, highlights re-based. */
function snippet(text: string, highlights: Highlight[]) {
  const chars = Array.from(text);
  const first = highlights[0]?.start ?? 0;
  const from = Math.max(0, first - 30);
  const to = Math.min(chars.length, from + SNIPPET_CHARS);
  const lead = from > 0 ? "…" : "";
  const shift = lead.length - from;
  return {
    snippet: lead + chars.slice(from, to).join("") + (to < chars.length ? "…" : ""),
    highlights: highlights
      .filter((h) => h.start >= from && h.end <= to)
      .map((h) => ({ start: h.start + shift, end: h.end + shift })),
  };
}

function plainExport(t: Transcript, format: ExportFormat): string {
  if (format === "json") return `${JSON.stringify(t, null, 2)}\n`;
  const lines = t.segments.map((s) => {
    const who = speakerName(t, s.speaker);
    const at = s.words[0] ? `[${clock(s.words[0].t0)}] ` : "";
    return `${at}${who ? `${who} : ` : ""}${segmentText(s)}`;
  });
  return `${t.title}\n(démo du navigateur : export simplifié)\n\n${lines.join("\n")}\n`;
}

export function createMockLibrary(): LibraryApi {
  let items = demoTranscripts();
  let settings: LibrarySettings = { save_dictations: true };
  const listeners = new Set<(c: LibraryChange) => void>();
  const notify = (change: LibraryChange) => {
    for (const l of listeners) l(change);
  };
  const find = (id: string) => {
    const d = items.find((x) => x.transcript.id === id);
    if (!d) throw `Transcription introuvable : ${id}`;
    return d;
  };

  return {
    demo: true,
    async list(query: ListQuery = {}): Promise<Page> {
      const sorted = [...items].sort((a, b) => {
        switch (query.sort ?? "newest") {
          case "oldest":
            return a.transcript.created_at.localeCompare(b.transcript.created_at);
          case "title":
            return a.transcript.title.localeCompare(b.transcript.title, "fr", { sensitivity: "base" });
          case "longest":
            return b.transcript.duration - a.transcript.duration;
          default:
            return b.transcript.created_at.localeCompare(a.transcript.created_at);
        }
      });
      const filtered = sorted.filter((d) => !query.origin || d.origin === query.origin);
      const offset = query.offset ?? 0;
      const limit = query.limit ?? 50;
      const count = (o: Origin) => items.filter((d) => d.origin === o).length;
      return {
        items: filtered.slice(offset, offset + limit).map(itemOf),
        total: filtered.length,
        offset,
        limit,
        counts: { all: items.length, dictation: count("dictation"), import: count("import"), meeting: count("meeting") },
      };
    },
    async search(query) {
      const terms = searchTerms(query.text);
      if (terms.length === 0) return [];
      const results: SearchResult[] = [];
      for (const d of items) {
        if (query.origin && d.origin !== query.origin) continue;
        const t = d.transcript;
        const titleHits = matchTerms(t.title, terms);
        const hits = t.segments.flatMap((s, index) => {
          const text = segmentText(s);
          const h = matchTerms(text, terms);
          if (!h) return [];
          return [{ index, segment_id: s.id, t0: s.words[0]?.t0 ?? null, speaker: s.speaker, ...snippet(text, h) }];
        });
        if (!titleHits && hits.length === 0) continue;
        results.push({
          item: itemOf(d),
          title_highlights: titleHits ?? [],
          hit_count: hits.length,
          hits: hits.slice(0, query.hits_per_item ?? 3),
        });
      }
      return results.sort((a, b) => Number(b.title_highlights.length > 0) - Number(a.title_highlights.length > 0));
    },
    async get(id): Promise<StoredTranscript | null> {
      const d = items.find((x) => x.transcript.id === id);
      return d ? { item: itemOf(d), transcript: structuredClone(d.transcript), audio_path: null } : null;
    },
    async rename(id, title) {
      const clean = title.trim();
      if (!clean) throw "le titre ne peut pas être vide";
      const d = find(id);
      d.transcript = { ...d.transcript, title: clean };
      notify({ kind: "renamed", id });
      return itemOf(d);
    },
    async remove(id) {
      const before = items.length;
      items = items.filter((d) => d.transcript.id !== id);
      const deleted = items.length < before;
      if (deleted) notify({ kind: "deleted", id });
      return { deleted, audio_removed: false };
    },
    async exportTo(id, format) {
      const t = find(id).transcript;
      const name = `${t.title.replace(/[/\\:*?"<>|]/g, "-")}.${EXPORT_EXTENSION[format]}`;
      const url = URL.createObjectURL(new Blob([plainExport(t, format)], { type: "text/plain;charset=utf-8" }));
      const a = document.createElement("a");
      a.href = url;
      a.download = name;
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
      return name;
    },
    async settings() {
      return settings;
    },
    async setSettings(s) {
      settings = { ...s };
      return settings;
    },
    async onChanged(cb) {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
  };
}
