// Download state machine of the « Modèles » screen, one entry per model:
//
//   idle ─start→ starting ─progress→ downloading ─finished(done)→ done
//                    │                  │  └─finished(error)→ error
//                    │                  └─cancel→ cancelling ─finished(cancelled)→ cancelled
//                    └─failed (command refused)→ error
//   cancelled / error / done ─start→ starting   (resume: the partial files are kept)
//
// The store lives at module level so a download keeps running (and its state
// stays visible) when the user leaves the screen and comes back.

import { useSyncExternalStore } from "react";
import type { DownloadOutcome, DownloadProgress, ModelError } from "@/types/models";

export type DownloadPhase = "idle" | "starting" | "downloading" | "cancelling" | "cancelled" | "done" | "error";

export interface DownloadEntry {
  phase: DownloadPhase;
  progress: DownloadProgress | null;
  error: ModelError | null;
  /** Set on `done`. */
  resumed?: boolean;
  unpinned?: boolean;
}

export type DownloadsState = Readonly<Record<string, DownloadEntry>>;

export type DownloadAction =
  | { type: "start"; modelId: string }
  | { type: "progress"; progress: DownloadProgress }
  | { type: "cancel"; modelId: string }
  | { type: "finished"; modelId: string; outcome: DownloadOutcome }
  /** The command itself failed (model busy, unknown…). */
  | { type: "failed"; modelId: string; error: ModelError }
  /** The backend reports a download running (page reloaded meanwhile). */
  | { type: "sync"; modelId: string }
  | { type: "clear"; modelId: string };

export const IDLE: DownloadEntry = { phase: "idle", progress: null, error: null };

const ACTIVE: ReadonlySet<DownloadPhase> = new Set(["starting", "downloading", "cancelling"]);

export function isActive(entry: DownloadEntry | undefined): boolean {
  return entry !== undefined && ACTIVE.has(entry.phase);
}

function set(state: DownloadsState, id: string, entry: DownloadEntry): DownloadsState {
  return { ...state, [id]: entry };
}

export function downloadsReducer(state: DownloadsState, action: DownloadAction): DownloadsState {
  switch (action.type) {
    case "start": {
      const cur = state[action.modelId] ?? IDLE;
      if (isActive(cur)) return state;
      // Keep the last progress after a cancel: the bar resumes from there.
      const progress = cur.phase === "cancelled" || cur.phase === "error" ? cur.progress : null;
      return set(state, action.modelId, { phase: "starting", progress, error: null });
    }
    case "progress": {
      const id = action.progress.model_id;
      const cur = state[id] ?? IDLE;
      if (cur.phase === "starting" || cur.phase === "downloading") {
        return set(state, id, { ...cur, phase: "downloading", progress: action.progress });
      }
      if (cur.phase === "cancelling") return set(state, id, { ...cur, progress: action.progress });
      return state; // late event after the end: ignored
    }
    case "cancel": {
      const cur = state[action.modelId];
      if (!cur || (cur.phase !== "starting" && cur.phase !== "downloading")) return state;
      return set(state, action.modelId, { ...cur, phase: "cancelling" });
    }
    case "finished": {
      const cur = state[action.modelId];
      // Both the command result and the event report the end: keep the first.
      if (!isActive(cur)) return state;
      const o = action.outcome;
      if (o.outcome === "done") {
        return set(state, action.modelId, {
          phase: "done",
          progress: cur?.progress ?? null,
          error: null,
          resumed: o.resumed,
          unpinned: o.unpinned,
        });
      }
      if (o.outcome === "cancelled") {
        return set(state, action.modelId, { phase: "cancelled", progress: cur?.progress ?? null, error: null });
      }
      return set(state, action.modelId, { phase: "error", progress: cur?.progress ?? null, error: o.error });
    }
    case "failed": {
      const cur = state[action.modelId];
      if (!isActive(cur)) return state;
      return set(state, action.modelId, { phase: "error", progress: cur?.progress ?? null, error: action.error });
    }
    case "sync": {
      const cur = state[action.modelId] ?? IDLE;
      if (isActive(cur)) return state;
      return set(state, action.modelId, { phase: "downloading", progress: cur.progress, error: null });
    }
    case "clear": {
      if (!(action.modelId in state)) return state;
      const next = { ...state };
      delete next[action.modelId];
      return next;
    }
  }
}

/** Estimated seconds left, when the speed and the total are known. */
export function etaSeconds(p: DownloadProgress | null): number | null {
  if (!p || p.total === null || p.bytes_per_sec <= 0) return null;
  return Math.max(0, (p.total - p.downloaded) / p.bytes_per_sec);
}

/** Converts whatever a Tauri command rejected with into a `ModelError`. */
export function toModelError(e: unknown): ModelError {
  if (e && typeof e === "object" && "kind" in e && typeof (e as ModelError).kind === "string") {
    const err = e as ModelError;
    return { ...err, message: typeof err.message === "string" ? err.message : "" };
  }
  if (e instanceof Error) return { kind: "other", message: e.message };
  return { kind: "other", message: typeof e === "string" ? e : JSON.stringify(e) };
}

// ------------------------------------------------------------------ store

export interface DownloadBackend {
  download(modelId: string): Promise<DownloadOutcome>;
  cancel(modelId: string): Promise<boolean>;
  onProgress(cb: (p: DownloadProgress) => void): Promise<() => void>;
  onFinished(cb: (modelId: string, outcome: DownloadOutcome) => void): Promise<() => void>;
}

export interface DownloadStore {
  getState(): DownloadsState;
  subscribe(listener: () => void): () => void;
  dispatch(action: DownloadAction): void;
  /** Starts (or resumes) a download; resolves with the final entry. */
  start(modelId: string, onEnd?: (entry: DownloadEntry) => void): void;
  cancel(modelId: string): void;
}

export function createDownloadStore(backend: DownloadBackend): DownloadStore {
  let state: DownloadsState = {};
  const listeners = new Set<() => void>();
  let wired = false;

  const dispatch = (action: DownloadAction) => {
    const next = downloadsReducer(state, action);
    if (next === state) return;
    state = next;
    for (const l of listeners) l();
  };

  const wire = () => {
    if (wired) return;
    wired = true;
    void backend.onProgress((p) => dispatch({ type: "progress", progress: p }));
    void backend.onFinished((modelId, outcome) => dispatch({ type: "finished", modelId, outcome }));
  };

  return {
    getState: () => state,
    subscribe(listener) {
      wire();
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    dispatch,
    start(modelId, onEnd) {
      wire();
      if (isActive(state[modelId])) return;
      dispatch({ type: "start", modelId });
      backend
        .download(modelId)
        .then((outcome) => dispatch({ type: "finished", modelId, outcome }))
        .catch((e: unknown) => dispatch({ type: "failed", modelId, error: toModelError(e) }))
        .finally(() => onEnd?.(state[modelId] ?? IDLE));
    },
    cancel(modelId) {
      if (!isActive(state[modelId])) return;
      dispatch({ type: "cancel", modelId });
      void backend.cancel(modelId);
    },
  };
}

export function useDownloads(store: DownloadStore): DownloadsState {
  return useSyncExternalStore(store.subscribe, store.getState, store.getState);
}
