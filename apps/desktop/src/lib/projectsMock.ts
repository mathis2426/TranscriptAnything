// Browser preview of the projects: an in-memory store with a demo project.
// Added sources become « ready » after a short delay and the report lists
// one theme per source.

import { classifyLine, fileName, splitLinks } from "@/lib/projectView";
import type {
  AddOutcome,
  AddRequest,
  ProjectChange,
  ProjectDetail,
  ProjectItem,
  ProjectSource,
  ProjectSynthesis,
  QueueStatus,
  SourceInput,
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
}

export function createMockProjects(readyAfterMs = 600): ProjectsApi {
  const projects = new Map<string, MockProject>();
  const changed = new Set<(c: ProjectChange) => void>();
  const queued = new Set<(q: QueueStatus) => void>();
  let n = 0;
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
    projects.set(item.id, { item, sources: [], synthesis: null, stale: false });
    return item;
  };

  const addSource = (p: MockProject, input: SourceInput, title: string) => {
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

  const demo = create("UI design (démo)");
  const demoProject = projects.get(demo.id)!;
  for (const [input, title] of [
    [{ kind: "youtube", url: "https://www.youtube.com/watch?v=demo1" }, "Les grilles en UI"],
    [{ kind: "document", path: "/Documents/charte.pdf" }, "Charte graphique"],
  ] as const) {
    const s = addSource(demoProject, input, title);
    s.status = "ready";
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
  });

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
