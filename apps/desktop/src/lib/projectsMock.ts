// Browser preview of the projects: an in-memory store with a demo project.
// Added sources become « ready » after a short delay; the demo project
// shows the course sheet of the mockup (projectsDemo.ts).

import { demoFrame, genericCourse, uiDesignCourse } from "@/lib/projectsDemo";
import { classifyLine, fileName, splitLinks } from "@/lib/projectView";
import type {
  AddOutcome,
  AddRequest,
  ModelChoice,
  ProjectChange,
  ProjectDetail,
  ProjectItem,
  ProjectPrefs,
  ProjectSource,
  ProjectSynthesis,
  QueueStatus,
  SourceInput,
  SourceNotes,
} from "@/types/projects";
import { idleQueue } from "@/types/projects";
import type { ProjectsApi } from "./projectsApi";

const MEDIA = /\.(mp3|wav|m4a|aac|flac|ogg|opus|mp4|mkv|mov|avi|webm)$/i;
const DOCS = /\.(pdf|docx|txt|md|markdown)$/i;

interface MockProject {
  item: ProjectItem;
  sources: ProjectSource[];
  synthesis: ProjectSynthesis | null;
  stale: boolean;
  prefs: ProjectPrefs;
}

export function createMockProjects(readyAfterMs = 600): ProjectsApi {
  const projects = new Map<string, MockProject>();
  const changed = new Set<(c: ProjectChange) => void>();
  const queued = new Set<(q: QueueStatus) => void>();
  let n = 0;
  let demoProject: MockProject | null = null;
  const id = (p: string) => `${p}-${++n}`;
  const now = () => Date.now();
  const emit = (projectId: string) => changed.forEach((cb) => cb({ project_id: projectId }));

  const refresh = (p: MockProject) => {
    p.item.source_count = p.sources.length;
    p.item.ready_count = p.sources.filter((s) => s.status === "ready").length;
    p.item.has_synthesis = p.synthesis !== null;
    p.item.updated_ms = now();
  };

  const synthesize = (p: MockProject) => {
    const ready = p.sources.filter((s) => s.status === "ready");
    p.synthesis =
      ready.length === 0
        ? null
        : {
            overview: "Synthèse de démonstration : dans l'application, l'IA locale la rédige à partir de chaque source.",
            themes: ready.map((s, i) => ({
              title: `Thème ${i + 1}`,
              summary: `Ce que dit « ${s.title} ».`,
              points: [
                {
                  text: "Un point clé, avec la source et le moment où il est dit.",
                  refs: [
                    {
                      source_id: s.id,
                      anchor: s.input.kind === "document" ? { kind: "page", page: 2 } : { kind: "time", t: 95 + i * 60 },
                    },
                  ],
                },
              ],
            })),
            outline: [
              { title: "Introduction", points: ["Pourquoi ce sujet"] },
              { title: "Les points clés", points: ready.map((s) => s.title) },
            ],
            generated_at: new Date().toISOString(),
            source_ids: ready.map((s) => s.id),
            fallback: false,
            course:
              p === demoProject && ready[0] && ready[1]
                ? uiDesignCourse(ready[0].id, ready[1].id)
                : genericCourse(ready),
          };
    p.stale = false;
    refresh(p);
  };

  const create = (title: string): ProjectItem => {
    const clean = title.trim();
    if (!clean) throw "le titre ne peut pas être vide";
    const item: ProjectItem = {
      id: id("pj"),
      title: clean,
      created_at: new Date().toISOString(),
      updated_ms: now(),
      source_count: 0,
      ready_count: 0,
      has_synthesis: false,
    };
    projects.set(item.id, {
      item,
      sources: [],
      synthesis: null,
      stale: false,
      prefs: { model: null, levels: {}, checked: [], figures: {} },
    });
    return item;
  };

  const addSource = (p: MockProject, input: SourceInput, title: string, ready = false) => {
    const s: ProjectSource = {
      id: id("ps"),
      project_id: p.item.id,
      input,
      title,
      status: "queued",
      error: null,
      transcript_id: input.kind === "transcript" ? input.transcript_id : null,
      document_id: null,
      has_themes: false,
      added_ms: now(),
    };
    p.sources.push(s);
    if (ready) {
      s.status = "ready";
      s.has_themes = true;
      return s;
    }
    setTimeout(() => {
      s.status = "summarizing";
      emit(p.item.id);
      setTimeout(() => {
        s.status = "ready";
        s.has_themes = true;
        synthesize(p);
        emit(p.item.id);
      }, readyAfterMs);
    }, readyAfterMs);
    return s;
  };

  const demo = create("UI UX design");
  demoProject = projects.get(demo.id)!;
  for (const [input, title] of [
    [{ kind: "youtube", url: "https://www.youtube.com/watch?v=premium01" }, "The Psychology of Premium Apps"],
    [
      { kind: "youtube", url: "https://www.youtube.com/watch?v=concepts1" },
      "Every UI/UX Concept Explained in Under 10 Minutes",
    ],
  ] as const) {
    addSource(demoProject, input, title, true);
  }
  synthesize(demoProject);

  const need = (projectId: string) => {
    const p = projects.get(projectId);
    if (!p) throw "Ce projet n'existe plus.";
    return p;
  };
  const detail = (p: MockProject): ProjectDetail => ({
    project: { ...p.item },
    sources: p.sources.map((s) => ({ ...s })),
    synthesis: p.synthesis,
    stale: p.stale,
    prefs: structuredClone(p.prefs),
  });
  const prefs = (pid: string, change: (prefs: ProjectPrefs) => void) => {
    const p = need(pid);
    change(p.prefs);
    emit(pid);
    return Promise.resolve(structuredClone(p.prefs));
  };
  const tiers: [ModelChoice["tier"], string, string, number, boolean][] = [
    ["fast", "Rapide", "Qwen3.5 2B", 1400, true],
    ["balanced", "Équilibré", "Qwen3.5 4B", 2700, true],
    ["quality", "Qualité", "Qwen3.5 9B", 5600, false],
  ];

  return {
    demo: true,
    list: () => Promise.resolve([...projects.values()].map((p) => ({ ...p.item })).sort((a, b) => b.updated_ms - a.updated_ms)),
    create: async (title) => create(title),
    rename: async (pid, title) => {
      const p = need(pid);
      if (!title.trim()) throw "le titre ne peut pas être vide";
      p.item.title = title.trim();
      return { ...p.item };
    },
    remove: async (pid) => projects.delete(pid),
    get: async (pid) => {
      const p = projects.get(pid);
      return p ? detail(p) : null;
    },
    add: async (pid, request: AddRequest): Promise<AddOutcome> => {
      const p = need(pid);
      const out: AddOutcome = { added: [], rejected: [] };
      for (const line of splitLinks(request.text ?? "")) {
        const kind = classifyLine(line);
        if (kind === null) out.rejected.push({ input: line, reason: "lien non reconnu" });
        else out.added.push(addSource(p, { kind, url: line }, line));
      }
      for (const path of request.paths ?? []) {
        if (MEDIA.test(path)) out.added.push(addSource(p, { kind: "media", path }, fileName(path)));
        else if (DOCS.test(path)) out.added.push(addSource(p, { kind: "document", path }, fileName(path)));
        else out.rejected.push({ input: fileName(path), reason: "type de fichier non pris en charge" });
      }
      for (const tid of request.transcripts ?? []) {
        out.added.push(addSource(p, { kind: "transcript", transcript_id: tid }, tid));
      }
      if (out.added.length > 0) {
        p.stale = true;
        refresh(p);
        emit(pid);
      }
      return out;
    },
    removeSource: async (sid) => {
      for (const p of projects.values()) {
        const i = p.sources.findIndex((s) => s.id === sid);
        if (i >= 0) {
          p.sources.splice(i, 1);
          synthesize(p);
          emit(p.item.id);
          return true;
        }
      }
      return false;
    },
    retrySource: async (sid) => {
      for (const p of projects.values()) {
        const s = p.sources.find((x) => x.id === sid);
        if (s) {
          s.status = "ready";
          s.error = null;
          synthesize(p);
          emit(p.item.id);
          return { ...s };
        }
      }
      throw "source introuvable";
    },
    regenerate: async (pid) => {
      synthesize(need(pid));
      emit(pid);
    },
    queue: async () => idleQueue,
    cancel: async () => idleQueue,
    pickFiles: async () => ["/Documents/notes.md"],
    setLevel: (pid, chapterId, level) =>
      prefs(pid, (p) => {
        if (level) p.levels[chapterId] = level;
        else delete p.levels[chapterId];
      }),
    setChecked: (pid, itemId, checked) =>
      prefs(pid, (p) => {
        p.checked = p.checked.filter((i) => i !== itemId);
        if (checked) p.checked.push(itemId);
      }),
    setModel: (pid, tier) =>
      prefs(pid, (p) => {
        p.model = tier;
      }),
    models: async (pid) => {
      const chosen = need(pid).prefs.model;
      const current = chosen === "fast" ? "fast" : "balanced";
      return tiers.map(([tier, label, name, size, installed], i) => ({
        tier,
        label,
        model_id: `qwen3.5-${(name.split(" ")[1] ?? "").toLowerCase()}-q4_k_m`,
        name,
        installed,
        size_mb: size,
        placement: installed ? "carte graphique" : null,
        minutes: installed ? 2 + i * 2 : null,
        selected: tier === current,
      }));
    },
    changeFigure: (pid, chapterId) => {
      const chapter = need(pid).synthesis?.course?.chapters.find((c) => c.id === chapterId);
      const moment = chapter?.moments.find((m) => m.anchor?.kind === "time" && m.anchor.t !== chapter.figure?.t);
      if (!chapter || !moment || moment.anchor?.kind !== "time") {
        return Promise.reject("Ce chapitre ne cite aucun autre moment de vidéo.");
      }
      const t = moment.anchor.t;
      return prefs(pid, (p) => {
        p.figures[chapterId] = { kind: "at", source_id: moment.source_id, t, file: `demo-${t}.jpg` };
      });
    },
    removeFigure: (pid, chapterId) =>
      prefs(pid, (p) => {
        p.figures[chapterId] = { kind: "removed" };
      }),
    frame: async (_pid, file) =>
      demoFrame(file === "demo-388.jpg" ? "Aucune connexion — appuyez sur Espace pour jouer" : "Capture de la vidéo"),
    sourceNotes: async (pid): Promise<SourceNotes[]> =>
      need(pid)
        .sources.filter((s) => s.status === "ready")
        .map((s, i) => ({
          source_id: s.id,
          title: s.title,
          overview: `Le résumé de « ${s.title} », tel que l'IA locale l'écrit pour la bibliothèque.`,
          themes: [
            {
              title: i === 0 ? "Les erreurs" : "Les bases de l'interface",
              summary: "",
              points: [
                {
                  text: "Une idée relevée dans la source, avec son moment.",
                  refs: [{ source_id: s.id, anchor: { kind: "time", t: 120 + i * 60 } }],
                },
              ],
            },
          ],
        })),
    exportMarkdown: async () => "/Documents/UI UX design.md",
    onChanged: async (cb) => {
      changed.add(cb);
      return () => changed.delete(cb);
    },
    onQueue: async (cb) => {
      queued.add(cb);
      return () => queued.delete(cb);
    },
  };
}
