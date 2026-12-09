// Real live dictation (Rust module `src-tauri/src/live`): payload types of the
// `live://*` events and `live_*` commands, runtime guards, and the reducer
// that keeps the Dictation screen state.
//
// Events: `live://status` (LiveStatus), `live://job-event` (JobEvent),
// `live://injection` (InjectionReport).

import {
  type JobEvent,
  type JobWarning,
  type LanguageProfile,
  isJobEvent,
  isLanguageProfile,
} from "@/types/core";
import { type LiveState, applySegment, emptyLiveState } from "./liveStore";

export const STATUS_EVENT = "live://status";
export const JOB_EVENT = "live://job-event";
export const INJECTION_EVENT = "live://injection";

export type ModelRole = "vad" | "live_pass1" | "final_pass2";

export interface ModelPick {
  role: ModelRole;
  /** Catalog id, also the folder name under the models directory. */
  model_id: string;
  name: string;
  /**
   * Model of the configuration chosen on the « Modèles » screen that this
   * one replaces because the live dictation cannot load it yet.
   */
  replaces?: string;
  /** Why `replaces` could not be used (French, from Rust), when known. */
  reason?: string;
  /** GPU the model runs on and its weight type; absent: the processor. */
  gpu?: string;
}

/** Result of `live_models`. */
export interface ModelPresence extends ModelPick {
  present: boolean;
  path: string;
  problem: string | null;
}

export type EngineStatus =
  | { state: "idle" }
  | { state: "loading"; step: number; total: number; current: string | null }
  | { state: "ready"; models: ModelPick[] }
  | { state: "failed"; error: string };

export type SessionStatus =
  | { state: "idle" }
  | { state: "starting" | "listening" | "finishing"; job_id: string; inject: boolean };

/** Mirror of `live::manager::LiveStatus`. */
export interface LiveStatus {
  armed: boolean;
  profile: LanguageProfile;
  slider: number;
  engines: EngineStatus;
  session: SessionStatus;
  start_pending: boolean;
  last_error: string | null;
}

/** Mirror of `ta_dictate::InjectionAction` (`tag = "type", content = "value"`). */
export type InjectionAction =
  | { type: "inject"; value: string }
  | { type: "backspace"; value: number };

/** Mirror of `live::session::InjectionReport`. */
export interface InjectionReport {
  job_id: string;
  actions: InjectionAction[];
  error: string | null;
}

// ------------------------------------------------------------------ guards

type Obj = Record<string, unknown>;
const isObj = (v: unknown): v is Obj => typeof v === "object" && v !== null && !Array.isArray(v);
const isStr = (v: unknown): v is string => typeof v === "string";
const isNum = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);

function isModelPick(v: unknown): v is ModelPick {
  return (
    isObj(v) &&
    (v.role === "vad" || v.role === "live_pass1" || v.role === "final_pass2") &&
    isStr(v.model_id) &&
    isStr(v.name) &&
    (v.replaces === undefined || isStr(v.replaces)) &&
    (v.reason === undefined || isStr(v.reason)) &&
    (v.gpu === undefined || isStr(v.gpu))
  );
}

export function isModelPresence(v: unknown): v is ModelPresence {
  return (
    isObj(v) &&
    isModelPick(v) &&
    typeof v.present === "boolean" &&
    isStr(v.path) &&
    (v.problem === null || isStr(v.problem))
  );
}

function isEngineStatus(v: unknown): v is EngineStatus {
  if (!isObj(v)) return false;
  switch (v.state) {
    case "idle":
      return true;
    case "loading":
      return isNum(v.step) && isNum(v.total) && (v.current === null || isStr(v.current));
    case "ready":
      return Array.isArray(v.models) && v.models.every(isModelPick);
    case "failed":
      return isStr(v.error);
    default:
      return false;
  }
}

function isSessionStatus(v: unknown): v is SessionStatus {
  if (!isObj(v)) return false;
  if (v.state === "idle") return true;
  return (
    (v.state === "starting" || v.state === "listening" || v.state === "finishing") &&
    isStr(v.job_id) &&
    typeof v.inject === "boolean"
  );
}

export function isLiveStatus(v: unknown): v is LiveStatus {
  return (
    isObj(v) &&
    typeof v.armed === "boolean" &&
    isLanguageProfile(v.profile) &&
    isNum(v.slider) &&
    isEngineStatus(v.engines) &&
    isSessionStatus(v.session) &&
    typeof v.start_pending === "boolean" &&
    (v.last_error === null || isStr(v.last_error))
  );
}

function isInjectionAction(v: unknown): v is InjectionAction {
  return (
    isObj(v) &&
    ((v.type === "inject" && isStr(v.value)) || (v.type === "backspace" && isNum(v.value)))
  );
}

export function isInjectionReport(v: unknown): v is InjectionReport {
  return (
    isObj(v) &&
    isStr(v.job_id) &&
    Array.isArray(v.actions) &&
    v.actions.every(isInjectionAction) &&
    (v.error === null || isStr(v.error))
  );
}

// ----------------------------------------------------------------- reducer

/** A discreet notice under the controls. */
export type Notice =
  | { id: number; jobId: string; kind: "warning"; warning: JobWarning; tMs: number }
  | { id: number; jobId: string; kind: "failed"; error: string }
  | { id: number; jobId: string; kind: "erase" }
  | { id: number; jobId: string; kind: "injection_error"; error: string };

export const MAX_NOTICES = 5;

export interface LiveSessionState {
  status: LiveStatus | null;
  /** Job whose transcript is shown (`live-N`). */
  jobId: string | null;
  transcript: LiveState;
  /** Newest last, at most `MAX_NOTICES`. */
  notices: Notice[];
  nextNoticeId: number;
  lastInjection: InjectionReport | null;
  /** Events of an older job that arrived late and were dropped. */
  staleJobEvents: number;
}

export const emptyLiveSession: LiveSessionState = {
  status: null,
  jobId: null,
  transcript: emptyLiveState,
  notices: [],
  nextNoticeId: 1,
  lastInjection: null,
  staleJobEvents: 0,
};

export type LiveSessionAction =
  | { type: "status"; status: LiveStatus }
  | { type: "job_event"; event: JobEvent }
  | { type: "injection"; report: InjectionReport }
  | { type: "clear" };

/** Sequence number of a job id `live-N` (`-1` if unknown). */
export function jobSeq(jobId: string | null): number {
  const m = jobId === null ? null : /(\d+)$/.exec(jobId);
  return m ? Number(m[1]) : -1;
}

/** Where an event of `jobId` goes: the current job, a newer one, or nowhere. */
function route(state: LiveSessionState, jobId: string): "current" | "newer" | "stale" {
  if (jobId === state.jobId) return "current";
  return jobSeq(jobId) > jobSeq(state.jobId) ? "newer" : "stale";
}

/** Shows `jobId` from now on: its transcript starts empty. */
function switchJob(state: LiveSessionState, jobId: string): LiveSessionState {
  return { ...state, jobId, transcript: emptyLiveState };
}

type DistributiveOmit<T, K extends PropertyKey> = T extends unknown ? Omit<T, K> : never;
type NewNotice = DistributiveOmit<Notice, "id">;

function addNotice(state: LiveSessionState, notice: NewNotice): LiveSessionState {
  const notices = [...state.notices, { ...notice, id: state.nextNoticeId } as Notice];
  return {
    ...state,
    notices: notices.slice(-MAX_NOTICES),
    nextNoticeId: state.nextNoticeId + 1,
  };
}

function applyJobEvent(state: LiveSessionState, event: JobEvent): LiveSessionState {
  const where = route(state, event.job_id);
  if (where === "stale") return { ...state, staleJobEvents: state.staleJobEvents + 1 };
  const s = where === "newer" ? switchJob(state, event.job_id) : state;
  switch (event.type) {
    case "segment_updated":
      return { ...s, transcript: applySegment(s.transcript, event.segment) };
    case "warning":
      return addNotice(s, {
        jobId: event.job_id,
        kind: "warning",
        warning: event.warning,
        tMs: event.t_ms,
      });
    case "failed":
      return addNotice(s, { jobId: event.job_id, kind: "failed", error: event.error });
    case "erase_previous_injection":
      return addNotice(s, { jobId: event.job_id, kind: "erase" });
    default:
      return s;
  }
}

export function liveSessionReducer(
  state: LiveSessionState,
  action: LiveSessionAction,
): LiveSessionState {
  switch (action.type) {
    case "clear":
      return { ...state, transcript: emptyLiveState, notices: [], lastInjection: null };
    case "status": {
      const { session } = action.status;
      const s = { ...state, status: action.status };
      // A new session clears the transcript as soon as it starts.
      if (session.state !== "idle" && route(s, session.job_id) === "newer") {
        return switchJob(s, session.job_id);
      }
      return s;
    }
    case "job_event":
      return applyJobEvent(state, action.event);
    case "injection": {
      const s = { ...state, lastInjection: action.report };
      return action.report.error === null
        ? s
        : addNotice(s, {
            jobId: action.report.job_id,
            kind: "injection_error",
            error: action.report.error,
          });
    }
  }
}

/** Validates a raw `live://job-event` payload. */
export function parseJobEvent(payload: unknown): JobEvent | null {
  return isJobEvent(payload) ? payload : null;
}

/** Whether a session is running (or starting / finishing). */
export function sessionActive(status: LiveStatus | null): boolean {
  return status !== null && (status.session.state !== "idle" || status.start_pending);
}
