// Hash routing of the main window (UI v2, docs/design/maquette-v2).
//
// The sidebar has four entries (Accueil, Projets, Bibliothèque, Réglages); every
// other screen hangs under one of them and keeps its own `#id`, so links such
// as `#dictation` or `#models` (Dictation panel, docs) still work.

export const SCREEN_IDS = [
  "home",
  "projects",
  "project",
  "library",
  "summary",
  "meeting",
  "dictation",
  "import",
  "models",
  "settings",
] as const;

export type ScreenId = (typeof SCREEN_IDS)[number];

/** Sidebar entries. */
export type NavId = "home" | "projects" | "library" | "settings";

export const NAV_IDS: readonly NavId[] = ["home", "projects", "library", "settings"];

export const DEFAULT_SCREEN: ScreenId = "home";

/** Screen reached through a sub-screen's back link (← Accueil, ← Réglages…). */
const PARENT: Partial<Record<ScreenId, NavId>> = {
  meeting: "home",
  dictation: "home",
  import: "home",
  summary: "library",
  project: "projects",
  models: "settings",
};

export function isScreenId(value: string): value is ScreenId {
  return (SCREEN_IDS as readonly string[]).includes(value);
}

/** Screen of a `location.hash` (`#models`, `#/models`); the home screen otherwise. */
export function screenFromHash(hash: string): ScreenId {
  const id = hash.replace(/^#\/?/, "").split(/[/?]/, 1)[0] ?? "";
  return isScreenId(id) ? id : DEFAULT_SCREEN;
}

/** Parent of a sub-screen, `null` for the sidebar entries themselves. */
export function parentOf(screen: ScreenId): NavId | null {
  return PARENT[screen] ?? null;
}

/** Sidebar entry highlighted for a screen. */
export function navFor(screen: ScreenId): NavId {
  return parentOf(screen) ?? (screen as NavId);
}

export function hrefOf(screen: ScreenId): string {
  return `#${screen}`;
}

/** Link to a library transcript in the Compte rendu view (`#summary/<id>`). */
export function hrefOfTranscript(id: string): string {
  return `#summary/${encodeURIComponent(id)}`;
}

/** Transcript id of a `#summary/<id>` hash, `null` for the bare preview. */
export function transcriptIdFromHash(hash: string): string | null {
  const m = /^#\/?summary\/([^/?]+)/.exec(hash);
  if (!m?.[1]) return null;
  try {
    return decodeURIComponent(m[1]);
  } catch {
    return null;
  }
}

/**
 * Link to a library transcript opened at a time (`#summary/<id>?t=42`) or
 * on a tab (`?tab=summary`).
 */
export function hrefOfTranscriptAt(id: string, options: { t?: number; tab?: "summary" | "transcript" }): string {
  const query = new URLSearchParams();
  if (options.tab) query.set("tab", options.tab);
  if (options.t !== undefined && Number.isFinite(options.t)) query.set("t", String(Math.max(0, Math.floor(options.t))));
  const q = query.toString();
  return q ? `${hrefOfTranscript(id)}?${q}` : hrefOfTranscript(id);
}

/** `t` (seconds) and `tab` of a `#summary/<id>?…` hash. */
export function transcriptQueryFromHash(hash: string): { t: number | null; tab: "summary" | "transcript" | null } {
  const i = hash.indexOf("?");
  const query = new URLSearchParams(i >= 0 ? hash.slice(i + 1) : "");
  const t = Number(query.get("t"));
  const tab = query.get("tab");
  return {
    t: query.has("t") && Number.isFinite(t) && t >= 0 ? t : null,
    tab: tab === "summary" || tab === "transcript" ? tab : null,
  };
}

/** Link to a project (`#project/<id>`). */
export function hrefOfProject(id: string): string {
  return `#project/${encodeURIComponent(id)}`;
}

/** Project id of a `#project/<id>` hash. */
export function projectIdFromHash(hash: string): string | null {
  const m = /^#\/?project\/([^/?]+)/.exec(hash);
  if (!m?.[1]) return null;
  try {
    return decodeURIComponent(m[1]);
  } catch {
    return null;
  }
}
