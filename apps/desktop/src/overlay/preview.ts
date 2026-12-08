/** Route of the floating dictation preview window (see `tauri.conf.json`). */
export const OVERLAY_HASH = "#/overlay";

/** Event emitted by Rust to the preview window (`src-tauri/src/overlay.rs`). */
export const PREVIEW_EVENT = "dictation://preview";

/** Whether the current page is the preview window. */
export function isOverlayRoute(hash: string): boolean {
  return hash === OVERLAY_HASH || hash.startsWith(`${OVERLAY_HASH}/`) || hash.startsWith(`${OVERLAY_HASH}?`);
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
