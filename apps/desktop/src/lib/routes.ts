// Hash routing of the main window (UI v2, docs/design/maquette-v2).
//
// The sidebar only has three entries (Accueil, Bibliothèque, Réglages); every
// other screen hangs under one of them and keeps its own `#id`, so links such
// as `#dictation` or `#models` (Dictation panel, docs) still work.

export const SCREEN_IDS = [
  "home",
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
export type NavId = "home" | "library" | "settings";

export const NAV_IDS: readonly NavId[] = ["home", "library", "settings"];

export const DEFAULT_SCREEN: ScreenId = "home";

/** Screen reached through a sub-screen's back link (← Accueil, ← Réglages…). */
const PARENT: Partial<Record<ScreenId, NavId>> = {
  meeting: "home",
  dictation: "home",
  import: "home",
  summary: "library",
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
