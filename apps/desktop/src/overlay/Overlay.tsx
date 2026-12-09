import { isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useT } from "@/lib/preferences";
import { cn } from "@/lib/utils";
import {
  LISTENING_PREVIEW,
  PRESSED_EVENT,
  PREVIEW_EVENT,
  type ShortcutMode,
  formatElapsed,
  isOverlayDemo,
  previewText,
  shortcutMode,
} from "./preview";

const RELEASED_EVENT = "dictation://released";

/** Heights of the five wave bars (mockup: docs/design/maquette-v2/Dictee.dc.html). */
const BARS = [12, 22, 28, 18, 10];

const DEMO_TEXT = "Pour la suite, je propose qu'on fasse un point jeudi après le call client, vers 14 h";

/** Subscribes to a Tauri event for the lifetime of the component. */
function useTauriEvent(event: string, handler: (payload: unknown) => void) {
  const ref = useRef(handler);
  useEffect(() => {
    ref.current = handler;
  });
  useEffect(() => {
    if (!isTauri()) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    listen(event, (e) => ref.current(e.payload)).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [event]);
}

/**
 * Floating dictation pill (preview window, `#/overlay`): wave, live text
 * (its end stays visible), timer and the hint to finish. The window is
 * 520 × 76 and not transparent (`tauri.conf.json`), so the pill fills it.
 */
export default function Overlay() {
  const t = useT();
  const demo = !isTauri() && isOverlayDemo(window.location.hash);
  const [text, setText] = useState(demo ? DEMO_TEXT : "");
  const [mode, setMode] = useState<ShortcutMode | null>(demo ? "push_to_talk" : null);
  const [startedAt, setStartedAt] = useState<number | null>(demo ? Date.now() - 7_000 : null);
  const [stoppedAt, setStoppedAt] = useState<number | null>(null);
  const [now, setNow] = useState(() => Date.now());

  // The window has no transparency: paint it with the pill colour.
  useEffect(() => {
    document.documentElement.classList.add("ta-overlay");
    return () => document.documentElement.classList.remove("ta-overlay");
  }, []);

  const restart = () => {
    const at = Date.now();
    setStartedAt(at);
    setStoppedAt(null);
    setNow(at);
  };

  useTauriEvent(PREVIEW_EVENT, (payload) => {
    const next = previewText(payload);
    // A session always opens with « J'écoute… ».
    if (next === LISTENING_PREVIEW) restart();
    setText(next);
  });
  useTauriEvent(PRESSED_EVENT, (payload) => {
    setMode(shortcutMode(payload));
    restart();
  });
  useTauriEvent(RELEASED_EVENT, () => setStoppedAt(Date.now()));

  const running = startedAt !== null && stoppedAt === null;
  useEffect(() => {
    if (!running || demo) return;
    const timer = window.setInterval(() => setNow(Date.now()), 500);
    return () => window.clearInterval(timer);
  }, [running, demo]);

  // Long dictations: keep the end of the text in view, fade the start.
  const viewport = useRef<HTMLDivElement>(null);
  const [overflowing, setOverflowing] = useState(false);
  useLayoutEffect(() => {
    const el = viewport.current;
    if (el) setOverflowing(el.scrollWidth > el.clientWidth + 1);
  }, [text]);

  const listening = text === "" || text === LISTENING_PREVIEW;
  const hint = !running ? null : mode === "toggle" ? t("overlay.pressAgain") : mode ? t("overlay.release") : null;
  const elapsed = startedAt === null ? null : formatElapsed((stoppedAt ?? now) - startedAt);

  const pill = (
    <div
      role="status"
      aria-live="polite"
      aria-label={t("overlay.label")}
      className="flex h-full w-full flex-col justify-center gap-1.5 overflow-hidden rounded-[24px] bg-[#2b2722] px-4 py-2 font-sans text-[#f4f1ea] select-none"
    >
      <div className="flex items-center gap-3.5">
        <div className={cn("ta-wave flex h-7 shrink-0 items-center gap-[3px]", !running && "ta-wave-idle")} aria-hidden>
          {BARS.map((h, i) => (
            <span key={i} className="w-[3px] rounded-[2px] bg-[#e0a84f]" style={{ height: h }} />
          ))}
        </div>
        <div
          ref={viewport}
          className={cn(
            "flex min-w-0 flex-1 overflow-hidden",
            overflowing && "justify-end [mask-image:linear-gradient(to_right,transparent,black_2.5rem)]",
          )}
        >
          <p className={cn("text-[15px] leading-normal whitespace-nowrap", listening && "opacity-60")}>
            {text || "…"}
          </p>
        </div>
        {elapsed && <span className="shrink-0 text-xs text-[#b9b1a5] tabular-nums">{elapsed}</span>}
      </div>
      {hint && (
        <div className="flex border-t border-[#3a352f] pt-1.5 text-xs text-[#cfc8bb]">
          <span className="ml-auto">{hint}</span>
        </div>
      )}
    </div>
  );

  if (!demo) return <div className="h-screen w-screen">{pill}</div>;

  // Outside the app (`#/overlay?demo`): the pill at its real size, over a
  // neutral backdrop, as in the mockup.
  return (
    <div className="flex h-screen w-screen items-end justify-center bg-[#d9dde3] pb-14">
      <div className="h-[76px] w-[520px] max-w-[calc(100vw-2rem)] shadow-[0_16px_48px_rgb(20_16_12/0.35)] rounded-[24px]">
        {pill}
      </div>
    </div>
  );
}
