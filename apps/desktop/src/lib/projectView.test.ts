import { afterEach, describe, expect, it, vi } from "vitest";
import { anchorLabel, chipLabel, classifyLine, fileName, refTarget, splitLinks, youtubeAt } from "@/lib/projectView";
import { createMockProjects } from "@/lib/projectsMock";
import { downloadOrder, formatSize } from "@/lib/readiness";
import type { ProjectSource } from "@/types/projects";

function source(over: Partial<ProjectSource>): ProjectSource {
  return {
    id: "s1",
    project_id: "p1",
    input: { kind: "youtube", url: "https://www.youtube.com/watch?v=abc" },
    title: "Les grilles en UI",
    status: "ready",
    error: null,
    transcript_id: "t1",
    document_id: null,
    has_themes: true,
    added_ms: 0,
    ...over,
  };
}

describe("links typed by the user", () => {
  it("keeps one trimmed link per non-empty line", () => {
    expect(splitLinks("  https://youtu.be/a \r\n\n https://example.com/b\n")).toEqual([
      "https://youtu.be/a",
      "https://example.com/b",
    ]);
  });

  it("tells YouTube videos from web pages and refuses the rest", () => {
    expect(classifyLine("https://www.youtube.com/watch?v=abc")).toBe("youtube");
    expect(classifyLine("https://youtu.be/abc")).toBe("youtube");
    expect(classifyLine("https://example.com/article")).toBe("web");
    expect(classifyLine("ftp://example.com/file")).toBeNull();
    expect(classifyLine("http://localhost/x")).toBeNull();
    expect(classifyLine("pas un lien")).toBeNull();
  });

  it("reads file names of Windows and Unix paths", () => {
    expect(fileName("C:\\Users\\a\\cours.pdf")).toBe("cours.pdf");
    expect(fileName("/home/a/notes.md")).toBe("notes.md");
  });
});

describe("source chips of the report", () => {
  it("labels times, pages and headings", () => {
    expect(anchorLabel({ kind: "time", t: 754.4 })).toBe("12:34");
    expect(anchorLabel({ kind: "time", t: 3725 })).toBe("1:02:05");
    expect(anchorLabel({ kind: "page", page: 3 })).toBe("p. 3");
    expect(anchorLabel({ kind: "heading", title: "Couleurs" })).toBe("Couleurs");
    expect(anchorLabel(null)).toBeNull();
  });

  it("shortens long titles and appends the place", () => {
    const sources = [source({ title: "Un titre de vidéo vraiment beaucoup trop long pour une puce" })];
    const label = chipLabel({ source_id: "s1", anchor: { kind: "time", t: 95 } }, sources, 20);
    expect(label).toBe("Un titre de vidéo v… · 1:35");
    expect(chipLabel({ source_id: "gone" }, sources)).toBe("?");
  });

  it("opens a video transcript at the cited time", () => {
    const sources = [source({})];
    expect(refTarget({ source_id: "s1", anchor: { kind: "time", t: 42 } }, sources)).toEqual({
      kind: "app",
      href: expect.stringMatching(/^#summary\/t1\?.*t=42/),
    });
    const noTime = refTarget({ source_id: "s1" }, sources);
    expect(noTime?.kind === "app" && noTime.href).toMatch(/tab=summary/);
  });

  it("opens web pages outside the app and has no target for documents", () => {
    const sources = [
      source({ id: "w", input: { kind: "web", url: "https://example.com/a" }, transcript_id: null }),
      source({ id: "d", input: { kind: "document", path: "/a.pdf" }, transcript_id: null, document_id: "doc" }),
    ];
    expect(refTarget({ source_id: "w" }, sources)).toEqual({ kind: "external", url: "https://example.com/a" });
    expect(refTarget({ source_id: "d", anchor: { kind: "page", page: 2 } }, sources)).toBeNull();
    expect(refTarget({ source_id: "nope" }, sources)).toBeNull();
  });

  it("links YouTube at a time", () => {
    expect(youtubeAt("https://www.youtube.com/watch?v=abc", 95.7)).toBe("https://www.youtube.com/watch?v=abc&t=95s");
    expect(youtubeAt("https://youtu.be/abc", null)).toBe("https://youtu.be/abc");
  });
});

describe("what the summaries need", () => {
  it("formats sizes in French and English", () => {
    expect(formatSize(1400, "fr")).toBe("1,4 Go");
    expect(formatSize(1400, "en")).toBe("1.4 GB");
    expect(formatSize(350, "fr")).toBe("350 Mo");
    expect(formatSize(null, "fr")).toBeNull();
    expect(formatSize(0, "en")).toBeNull();
  });

  it("downloads the runtime first, once", () => {
    const order = downloadOrder([
      { id: "qwen3.5-2b", name: "Qwen3.5 2B" },
      { id: "llama-server", name: "Moteur" },
      { id: "qwen3.5-2b", name: "Qwen3.5 2B" },
    ]);
    expect(order.map((m) => m.id)).toEqual(["llama-server", "qwen3.5-2b"]);
  });
});

describe("browser preview of the projects", () => {
  afterEach(() => vi.useRealTimers());

  it("adds links and files, refuses the rest, then writes a themed report", async () => {
    vi.useFakeTimers();
    const api = createMockProjects(10);
    const project = await api.create("UI design");
    const changes: string[] = [];
    await api.onChanged((c) => changes.push(c.project_id));

    const outcome = await api.add(project.id, {
      text: "https://youtu.be/a\nhttps://example.com/article\nn'importe quoi",
      paths: ["C:\\cours.pdf", "/video.mp4", "/archive.zip"],
    });
    expect(outcome.added.map((s) => s.input.kind)).toEqual(["youtube", "web", "document", "media"]);
    expect(outcome.rejected.map((r) => r.input)).toEqual(["n'importe quoi", "archive.zip"]);
    expect((await api.get(project.id))?.stale).toBe(true);

    await vi.advanceTimersByTimeAsync(50);
    const detail = await api.get(project.id);
    expect(detail?.sources.every((s) => s.status === "ready")).toBe(true);
    expect(detail?.synthesis?.themes).toHaveLength(4);
    expect(detail?.synthesis?.outline.length).toBeGreaterThan(0);
    expect(changes).toContain(project.id);

    await api.removeSource(outcome.added[0]?.id ?? "");
    expect((await api.get(project.id))?.synthesis?.source_ids).toHaveLength(3);
  });

  it("refuses an empty title", async () => {
    const api = createMockProjects();
    await expect(api.create("   ")).rejects.toBeTruthy();
  });
});
