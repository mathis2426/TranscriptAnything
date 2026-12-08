import { isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { PREVIEW_EVENT, previewText } from "./preview";

/**
 * Minimal floating preview window: shows the text sent by Rust through
 * `dictation://preview`. The styled grey → black → cleaned rendering comes
 * with the Dictation screen work.
 */
export default function Overlay() {
  const [text, setText] = useState("");

  useEffect(() => {
    if (!isTauri()) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    listen(PREVIEW_EVENT, (event) => setText(previewText(event.payload))).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  return (
    <div className="flex h-screen w-screen items-center overflow-hidden rounded-lg bg-neutral-900 px-4 text-neutral-50 select-none">
      <p className="line-clamp-2 w-full text-sm leading-snug" aria-live="polite">
        {text || "…"}
      </p>
    </div>
  );
}
