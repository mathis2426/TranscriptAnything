/** Route of the floating dictation preview window (see `tauri.conf.json`). */
export const OVERLAY_HASH = "#/overlay";

/** Event emitted by Rust to the preview window (`src-tauri/src/overlay.rs`). */
export const PREVIEW_EVENT = "dictation://preview";

/** Emitted by Rust when a shortcut dictation starts (`src-tauri/src/dictation.rs`). */
export const PRESSED_EVENT = "dictation://pressed";

/** Emitted by Rust when Escape cancels the dictation (nothing is inserted). */
export const CANCELLED_EVENT = "dictation://cancelled";

/** First preview text of a session (`LISTENING_PREVIEW`, `src-tauri/src/live/session.rs`). */
export const LISTENING_PREVIEW = "J'écoute…";

/** How the shortcut drives a dictation (`ta_dictate::ShortcutMode`). */
export type ShortcutMode = "push_to_talk" | "toggle";

/** Whether the current page is the preview window. */
export function isOverlayRoute(hash: string): boolean {
  return hash === OVERLAY_HASH || hash.startsWith(`${OVERLAY_HASH}/`) || hash.startsWith(`${OVERLAY_HASH}?`);
}

/** Demo content outside Tauri (`#/overlay?demo`), for the screenshots of the docs. */
export function isOverlayDemo(hash: string): boolean {
  return isOverlayRoute(hash) && /[?&]demo\b/.test(hash);
}

/** Text of a `dictation://preview` payload (`{ text: string }`); "" if malformed. */
export function previewText(payload: unknown): string {
  if (typeof payload === "string") return payload;
  if (payload !== null && typeof payload === "object" && "text" in payload) {
    const text = (payload as { text: unknown }).text;
    if (typeof text === "string") return text;
  }
  return "";
}

/** Mode of a `dictation://pressed` payload (`{ mode }`); `null` if malformed. */
export function shortcutMode(payload: unknown): ShortcutMode | null {
  if (payload !== null && typeof payload === "object" && "mode" in payload) {
    const mode = (payload as { mode: unknown }).mode;
    if (mode === "push_to_talk" || mode === "toggle") return mode;
  }
  return null;
}

/** `m:ss` timer of the pill. */
export function formatElapsed(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}
