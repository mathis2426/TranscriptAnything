// Pure helpers of the « Projets » screens: links typed by the user, source
// chips of the report (labels and where a click goes).

import type { MessageKey } from "@/i18n/messages";
import { hrefOfTranscriptAt } from "@/lib/routes";
import type { Anchor, ProjectSource, SourceInput, SourceRef, SourceStatus } from "@/types/projects";

/** Non-empty trimmed lines of the links box. */
export function splitLinks(text: string): string[] {
  return text
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.length > 0);
}

const YOUTUBE_HOST = /^(?:www\.|m\.|music\.)?(?:youtube\.com|youtu\.be|youtube-nocookie\.com)$/i;

/** What a line will become (the app checks again): `null` when refused. */
export function classifyLine(line: string): "youtube" | "web" | null {
  let url: URL;
  try {
    url = new URL(line.trim());
  } catch {
    return null;
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") return null;
  if (YOUTUBE_HOST.test(url.hostname)) return "youtube";
  return url.hostname.includes(".") ? "web" : null;
}

/** `12:34`, `1:02:05`, `p. 3`, the heading itself. */
export function anchorLabel(anchor: Anchor | null | undefined): string | null {
  if (!anchor) return null;
  switch (anchor.kind) {
    case "time": {
      const s = Math.max(0, Math.round(anchor.t));
      const h = Math.floor(s / 3600);
      const m = Math.floor(s / 60) % 60;
      const sec = String(s % 60).padStart(2, "0");
      return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${sec}` : `${m}:${sec}`;
    }
    case "page":
      return `p. ${anchor.page}`;
    case "heading":
      return anchor.title;
  }
}

export function kindKey(input: SourceInput): MessageKey {
  return `project.kind.${input.kind}` as MessageKey;
}

export function statusKey(status: SourceStatus): MessageKey {
  return `project.status.${status}` as MessageKey;
}

export function isBusy(status: SourceStatus): boolean {
  return status === "queued" || status === "transcribing" || status === "summarizing";
}

/** A YouTube link at a time (`&t=123s`), for the report and Notion. */
export function youtubeAt(url: string, t: number | null): string {
  if (t === null) return url;
  try {
    const u = new URL(url);
    u.searchParams.set("t", `${Math.max(0, Math.floor(t))}s`);
    return u.toString();
  } catch {
    return url;
  }
}

/** Where a click on a source chip goes. */
export type RefTarget = { kind: "app"; href: string } | { kind: "external"; url: string } | null;

export function refTarget(ref: SourceRef, sources: readonly ProjectSource[]): RefTarget {
  const source = sources.find((s) => s.id === ref.source_id);
  if (!source) return null;
  const t = ref.anchor?.kind === "time" ? ref.anchor.t : undefined;
  if (source.transcript_id) {
    return {
      kind: "app",
      href: hrefOfTranscriptAt(source.transcript_id, t === undefined ? { tab: "summary" } : { t, tab: "transcript" }),
    };
  }
  if (source.input.kind === "web") return { kind: "external", url: source.input.url };
  return null;
}

/** Text of a chip: short source title, then the place in it. */
export function chipLabel(ref: SourceRef, sources: readonly ProjectSource[], max = 32): string {
  const source = sources.find((s) => s.id === ref.source_id);
  let title = source?.title ?? "?";
  if ([...title].length > max) title = `${[...title].slice(0, max - 1).join("").trimEnd()}…`;
  const at = anchorLabel(ref.anchor);
  return at ? `${title} · ${at}` : title;
}

/** Sources cited by a report, in the order of the project. */
export function citedSources(refs: readonly SourceRef[], sources: readonly ProjectSource[]): ProjectSource[] {
  const ids = new Set(refs.map((r) => r.source_id));
  return sources.filter((s) => ids.has(s.id));
}

/** File name of a path (Windows or Unix). */
export function fileName(path: string): string {
  return path.split(/[/\\]/).pop() ?? path;
}
