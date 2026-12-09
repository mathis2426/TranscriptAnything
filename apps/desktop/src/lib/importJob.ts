// « Un fichier ou une vidéo » (Rust module `src-tauri/src/import`): payload
// types of the `import://*` events and `import_*` commands, runtime guards,
// and the reducer that keeps the Import screen state.
//
// Events: `import://status` (ImportStatus), `import://job-event` (JobEvent
// of the batch job: progress, segment_updated…), `import://finished` (the
// finished Transcript).

import {
  type JobEvent,
  type LanguageProfile,
  type Provenance,
  type Segment,
  type Transcript,
  isLanguageProfile,
  isTranscript,
} from "@/types/core";
import { type LiveState, applySegment, emptyLiveState, orderedSegments } from "./liveStore";

export const STATUS_EVENT = "import://status";
export const JOB_EVENT = "import://job-event";
export const FINISHED_EVENT = "import://finished";

export type ImportSource = { kind: "file"; path: string } | { kind: "url"; url: string };

export type ImportPhase = "idle" | "running" | "finished" | "failed" | "cancelled";

export type ImportStep = "tools" | "subtitles" | "video" | "extract" | "models" | "transcribe";

export const IMPORT_STEPS: readonly ImportStep[] = [
  "tools",
  "subtitles",
  "video",
  "extract",
  "models",
  "transcribe",
];

/** Mirror of `import::job::ImportOptions`. */
export interface ImportOptions {
  /** YouTube: use the video's subtitles when there are some (no download, no models). */
  use_subtitles: boolean;
}

export const DEFAULT_IMPORT_OPTIONS: ImportOptions = { use_subtitles: true };

/** Mirror of `ta_pipeline::BatchReport`. */
export interface BatchReport {
  audio_s: number;
  elapsed_s: number;
  rtf: number;
  segments: number;
  redecoded: number;
  failed: number;
  engine: string;
  fallback: string | null;
}

/** Mirror of `import::job::ImportStatus`. */
export interface ImportStatus {
  job_id: string | null;
  phase: ImportPhase;
  source: ImportSource | null;
  profile: LanguageProfile;
  steps: ImportStep[];
  step: ImportStep | null;
  /** Progress of the current step in [0, 1]; `null`: unknown. */
  fraction: number | null;
  detail: string | null;
  eta_s: number | null;
  title: string | null;
  duration_s: number | null;
  segments: number;
  error: string | null;
  missing_models: boolean;
  notice: string | null;
  report: BatchReport | null;
  /** How the text was produced (absent from older back ends). */
  provenance?: Provenance | null;
}

export type ImportPurpose = "vad" | "transcription" | "guard";

/** Result of `import_models`. */
export interface ImportModel {
  model_id: string;
  name: string;
  present: boolean;
  path: string;
  problem: string | null;
  purpose: ImportPurpose;
  /** `false` for the guard: the transcription runs without it. */
  required: boolean;
  /** Model of the chosen configuration this one stands in for, and why. */
  replaces?: string;
  reason?: string;
}

// ------------------------------------------------------------------ guards

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null;
}

const PHASES: readonly string[] = ["idle", "running", "finished", "failed", "cancelled"];

export function isImportStep(v: unknown): v is ImportStep {
  return typeof v === "string" && (IMPORT_STEPS as readonly string[]).includes(v);
}

export function isImportStatus(v: unknown): v is ImportStatus {
  return (
    isObject(v) &&
    typeof v.phase === "string" &&
    PHASES.includes(v.phase) &&
    isLanguageProfile(v.profile) &&
    Array.isArray(v.steps) &&
    v.steps.every(isImportStep) &&
    (v.step === null || isImportStep(v.step)) &&
    typeof v.segments === "number" &&
    typeof v.missing_models === "boolean"
  );
}

export function isImportModel(v: unknown): v is ImportModel {
  return (
    isObject(v) &&
    typeof v.model_id === "string" &&
    typeof v.name === "string" &&
    typeof v.present === "boolean" &&
    typeof v.required === "boolean" &&
    typeof v.purpose === "string"
  );
}

export { isTranscript };

// ------------------------------------------------------------------ state

export interface ImportState {
  status: ImportStatus | null;
  /** Job the segments and the transcript belong to. */
  jobId: string | null;
  /** Segments received while the job runs. */
  live: LiveState;
  /** The finished transcript. */
  transcript: Transcript | null;
}

export const emptyImportState: ImportState = {
  status: null,
  jobId: null,
  live: emptyLiveState,
  transcript: null,
};

export type ImportAction =
  | { type: "status"; status: ImportStatus }
  | { type: "job_event"; event: JobEvent }
  | { type: "finished"; transcript: Transcript }
  | { type: "reset" };

export function importReducer(state: ImportState, action: ImportAction): ImportState {
  switch (action.type) {
    case "reset":
      // Back to the form; the profile stays.
      return state.status
        ? { ...emptyImportState, status: idleStatus(state.status.profile) }
        : emptyImportState;
    case "status": {
      const { status } = action;
      if (status.job_id !== null && status.job_id !== state.jobId) {
        // A new job: forget the previous one.
        return { status, jobId: status.job_id, live: emptyLiveState, transcript: null };
      }
      return { ...state, status };
    }
    case "job_event": {
      const { event } = action;
      if (state.jobId !== null && event.job_id !== state.jobId) return state;
      if (event.type !== "segment_updated") return state;
      return { ...state, jobId: event.job_id, live: applySegment(state.live, event.segment) };
    }
    case "finished": {
      const { transcript } = action;
      if (state.jobId !== null && transcript.id !== state.jobId) return state;
      return { ...state, jobId: transcript.id, transcript };
    }
  }
}

export function idleStatus(profile: LanguageProfile): ImportStatus {
  return {
    job_id: null,
    phase: "idle",
    source: null,
    profile,
    steps: [],
    step: null,
    fraction: null,
    detail: null,
    eta_s: null,
    title: null,
    duration_s: null,
    segments: 0,
    error: null,
    missing_models: false,
    notice: null,
    report: null,
    provenance: null,
  };
}

/** Segments to show: the finished transcript, else those received so far. */
export function shownSegments(state: ImportState): Segment[] {
  return state.transcript?.segments ?? orderedSegments(state.live);
}

export type StepState = "done" | "active" | "pending" | "stopped";

/** State of each step of the job, for the step list. */
export function stepStates(status: ImportStatus): { step: ImportStep; state: StepState }[] {
  const current = status.step === null ? -1 : status.steps.indexOf(status.step);
  return status.steps.map((step, i) => {
    let state: StepState;
    if (status.phase === "finished") state = "done";
    else if (i < current) state = "done";
    else if (i === current) state = status.phase === "running" ? "active" : "stopped";
    else state = "pending";
    return { step, state };
  });
}

// ------------------------------------------------------------- formatting

/** `m:ss`, or `h:mm:ss` from one hour. */
export function formatClock(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s / 60) % 60);
  const ss = String(s % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

/** Remaining time rounded for people: `null` under a minute. */
export function etaMinutes(seconds: number | null): number | null | undefined {
  if (seconds === null || !Number.isFinite(seconds)) return undefined;
  return seconds < 60 ? null : Math.round(seconds / 60);
}

function segmentText(segment: Segment): string {
  let out = "";
  for (const w of segment.words) {
    const tight = /^[,.)\]…]/.test(w.text);
    out += out === "" || tight ? w.text : ` ${w.text}`;
  }
  return out;
}

export { segmentText };

/** The whole transcript as text: one `[m:ss] text` line per segment. */
export function transcriptText(segments: Segment[]): string {
  return segments
    .map((s) => `[${formatClock(s.words[0]?.t0 ?? 0)}] ${segmentText(s)}`)
    .join("\n");
}

const YOUTUBE_HOSTS = ["youtube.com", "youtu.be", "youtube-nocookie.com"];

/** Quick check before enabling « Transcrire » (Rust validates for real). */
export function looksLikeYoutubeUrl(text: string): boolean {
  let url: URL;
  try {
    url = new URL(text.trim());
  } catch {
    return false;
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") return false;
  const host = url.hostname.toLowerCase();
  return YOUTUBE_HOSTS.some((h) => host === h || host.endsWith(`.${h}`));
}

/** File name of a path (Windows or POSIX separators). */
export function fileName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}
