// Local AI summary of a library transcript (Rust module
// `src-tauri/src/summary.rs`): payload types of `summary://status` and the
// `summary_*` / `library_summarize` commands, runtime guards, the Tauri API
// and its browser mock, and the hook of the Compte rendu screen.

import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useState } from "react";
import { type Summary, isSummary } from "@/types/core";

export const SUMMARY_STATUS_EVENT = "summary://status";

export type SummaryPhase = "idle" | "running" | "finished" | "failed" | "cancelled";
export type SummaryStep = "loading_model" | "analysing" | "merging" | "saving";

/** A file to download from the « Modèles » screen. */
export interface MissingModel {
  id: string;
  name: string;
  /** Download size, when the catalog knows it. */
  size_mb?: number | null;
}

/** Mirror of `summary::SummaryStatus`. */
export interface SummaryStatus {
  job_id: string | null;
  transcript_id: string | null;
  phase: SummaryPhase;
  step: SummaryStep | null;
  /** Requests done / planned (blocks, plus the merge). */
  done: number;
  total: number;
  fraction: number;
  model: string | null;
  placement: string | null;
  /** Started by the app after an import. */
  automatic: boolean;
  error: string | null;
  missing: MissingModel[];
  summary: Summary | null;
  /** Transcripts waiting for their summary (model missing, or another one running). */
  queued?: string[];
}

/** Mirror of `summary::SummaryAvailability`. */
export interface SummaryAvailability {
  ready: boolean;
  model: string | null;
  placement: string | null;
  message: string | null;
  missing: MissingModel[];
}

const PHASES: readonly string[] = ["idle", "running", "finished", "failed", "cancelled"];
const STEPS: readonly string[] = ["loading_model", "analysing", "merging", "saving"];

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null;
}

function isMissingModel(v: unknown): v is MissingModel {
  return isObject(v) && typeof v.id === "string" && typeof v.name === "string";
}

export function isSummaryStatus(v: unknown): v is SummaryStatus {
  return (
    isObject(v) &&
    typeof v.phase === "string" &&
    PHASES.includes(v.phase) &&
    (v.step === null || (typeof v.step === "string" && STEPS.includes(v.step))) &&
    typeof v.done === "number" &&
    typeof v.total === "number" &&
    typeof v.fraction === "number" &&
    Array.isArray(v.missing) &&
    v.missing.every(isMissingModel) &&
    (v.summary === null || isSummary(v.summary))
  );
}

export function isSummaryAvailability(v: unknown): v is SummaryAvailability {
  return isObject(v) && typeof v.ready === "boolean" && Array.isArray(v.missing) && v.missing.every(isMissingModel);
}

export const idleSummaryStatus: SummaryStatus = {
  job_id: null,
  transcript_id: null,
  phase: "idle",
  step: null,
  done: 0,
  total: 0,
  fraction: 0,
  model: null,
  placement: null,
  automatic: false,
  error: null,
  missing: [],
  summary: null,
  queued: [],
};

/** What the screen needs from the back end (Tauri or the browser mock). */
export interface SummaryApi {
  demo: boolean;
  availability(): Promise<SummaryAvailability>;
  status(): Promise<SummaryStatus>;
  /** Starts (or joins) the summary of a library transcript. */
  start(id: string): Promise<SummaryStatus>;
  cancel(): Promise<SummaryStatus>;
  /** Subscribes to `summary://status`; returns the unsubscribe function. */
  subscribe(cb: (status: SummaryStatus) => void): () => void;
}

function checked<T>(guard: (v: unknown) => v is T, what: string) {
  return (v: unknown): T => {
    if (!guard(v)) throw new Error(`unexpected ${what}`);
    return v;
  };
}

const asStatus = checked(isSummaryStatus, "summary status");

export const tauriSummaryApi: SummaryApi = {
  demo: false,
  availability: async () => checked(isSummaryAvailability, "availability")(await invoke("summary_availability")),
  status: async () => asStatus(await invoke("summary_status")),
  start: async (id) => asStatus(await invoke("library_summarize", { id })),
  cancel: async () => asStatus(await invoke("summary_cancel")),
  subscribe: (cb) => {
    let disposed = false;
    let un: (() => void) | null = null;
    listen(SUMMARY_STATUS_EVENT, (e) => {
      if (isSummaryStatus(e.payload)) cb(e.payload);
    })
      .then((u) => (disposed ? u() : (un = u)))
      .catch(() => undefined);
    return () => {
      disposed = true;
      un?.();
    };
  },
};

const DEMO_SUMMARY: Summary = {
  overview:
    "Résumé de démonstration : dans l'application, il est écrit par l'IA locale à partir de la transcription, sans Internet.",
  key_points: ["Les points clés de l'enregistrement apparaissent ici.", "Chaque partie est horodatée."],
  decisions: [],
  actions: [],
  open_questions: [],
  sections: [
    { t0: 0, t1: 600, title: "Introduction", text: "Ce dont parle le début de l'enregistrement." },
    { t0: 600, t1: 1200, title: "Suite", text: "Ce dont parle la suite." },
  ],
};

/** Browser preview: a simulated summary of four steps. */
export function createMockSummaryApi(tickMs = 400): SummaryApi {
  let status: SummaryStatus = idleSummaryStatus;
  let timer: ReturnType<typeof setInterval> | null = null;
  const listeners = new Set<(s: SummaryStatus) => void>();
  const emit = (next: SummaryStatus) => {
    status = next;
    listeners.forEach((cb) => cb(status));
  };
  const stop = () => {
    if (timer !== null) clearInterval(timer);
    timer = null;
  };
  let jobs = 0;
  return {
    demo: true,
    availability: () =>
      Promise.resolve({ ready: true, model: "Qwen3.5 2B", placement: "processeur", message: null, missing: [] }),
    status: () => Promise.resolve(status),
    start: (id) => {
      if (status.phase === "running") return Promise.resolve(status);
      jobs += 1;
      emit({
        ...idleSummaryStatus,
        job_id: `demo-summary-${jobs}`,
        transcript_id: id,
        phase: "running",
        step: "loading_model",
        total: 3,
        model: "Qwen3.5 2B",
        placement: "processeur",
      });
      timer = setInterval(() => {
        const done = status.done + 1;
        if (done > status.total) {
          stop();
          emit({ ...status, phase: "finished", step: null, fraction: 1, summary: DEMO_SUMMARY });
          return;
        }
        const step: SummaryStep = done < status.total - 1 ? "analysing" : done === status.total - 1 ? "merging" : "saving";
        emit({ ...status, step, done, fraction: done / status.total });
      }, tickMs);
      return Promise.resolve(status);
    },
    cancel: () => {
      if (status.phase === "running") {
        stop();
        emit({ ...status, phase: "cancelled", step: null });
      }
      return Promise.resolve(status);
    },
    subscribe: (cb) => {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
  };
}

export const summaryApi: SummaryApi = isTauri() ? tauriSummaryApi : createMockSummaryApi();

/** Percentage shown by the progress bar. */
export function summaryPercent(status: SummaryStatus): number {
  return Math.round(Math.min(1, Math.max(0, status.fraction)) * 100);
}

export interface SummaryJob {
  /** Status of the job when it concerns this transcript, else `null`. */
  status: SummaryStatus | null;
  /** This transcript waits for its summary (started automatically later). */
  queued: boolean;
  availability: SummaryAvailability | null;
  start(): Promise<void>;
  cancel(): Promise<void>;
  demo: boolean;
}

/** The summary job of transcript `id`, kept in sync with the back end. */
export function useSummaryJob(
  id: string,
  onError: (message: string) => void,
  api: SummaryApi = summaryApi,
): SummaryJob {
  const [status, setStatus] = useState<SummaryStatus | null>(null);
  const [availability, setAvailability] = useState<SummaryAvailability | null>(null);
  const [queued, setQueued] = useState(false);

  useEffect(() => {
    let current = true;
    const take = (s: SummaryStatus) => {
      if (!current) return;
      setQueued((s.queued ?? []).includes(id));
      if (s.transcript_id === id) setStatus(s);
    };
    const un = api.subscribe(take);
    api
      .status()
      .then(take)
      .catch(() => undefined);
    api
      .availability()
      .then((a) => current && setAvailability(a))
      .catch(() => undefined);
    return () => {
      current = false;
      un();
    };
  }, [id, api]);

  const start = useCallback(async () => {
    try {
      const s = await api.start(id);
      if (s.transcript_id === id) setStatus(s);
    } catch (e) {
      onError(typeof e === "string" ? e : e instanceof Error ? e.message : String(e));
    }
  }, [id, api, onError]);

  const cancel = useCallback(async () => {
    await api.cancel().catch(() => undefined);
  }, [api]);

  return { status, queued, availability, start, cancel, demo: api.demo };
}
