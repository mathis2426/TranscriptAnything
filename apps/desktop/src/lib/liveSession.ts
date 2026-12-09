// Real live dictation (Rust module `src-tauri/src/live`): payload types of the
// `live://*` events and `live_*` commands, runtime guards, and the reducer
// that keeps the Dictation screen state.
//
// Events: `live://status` (LiveStatus), `live://job-event` (JobEvent),
// `live://injection` (InjectionReport), `live://level` (AudioLevel).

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
export const LEVEL_EVENT = "live://level";
/** To the preview window and the main one: the correction mode changed. */
export const CORRECTION_EVENT = "dictation://correction";

/** `cleaning` and `llm_runtime` are optional (local AI cleaning). */
export type ModelRole = "vad" | "live_pass1" | "final_pass2" | "cleaning" | "llm_runtime";
const MODEL_ROLES: readonly string[] = ["vad", "live_pass1", "final_pass2", "cleaning", "llm_runtime"];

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
  /** Not needed to dictate: without it the cleaning keeps the rules only. */
  optional: boolean;
}

/** Mirror of `llm::CleaningStatus`: the local AI cleans, or the rules only. */
export type CleaningStatus =
  | { state: "llm"; model: string; placement: string }
  | { state: "rules_only"; reason: string; missing: boolean };

export type EngineStatus =
  | { state: "idle" }
  | { state: "loading"; step: number; total: number; current: string | null }
  | { state: "ready"; models: ModelPick[]; cleaning: CleaningStatus }
  | { state: "failed"; error: string };

/** Mirror of `live::settings::CorrectionMode` (mockup: Brut / Propre / Reformulé). */
export type CorrectionMode = "raw" | "clean" | "rewrite";
export const CORRECTION_MODES: readonly CorrectionMode[] = ["raw", "clean", "rewrite"];
/** « Reformulé » needs a rewrite contract the cleaning does not have yet. */
export const AVAILABLE_CORRECTION_MODES: readonly CorrectionMode[] = ["raw", "clean"];

/** Chosen microphone (`live::settings::MicChoice`). */
export interface MicChoice {
  id: string;
  name: string;
}

/** Result of `live_microphones` (`live::settings::MicrophoneInfo`). */
export interface MicrophoneInfo extends MicChoice {
  is_default: boolean;
  /** Bluetooth hands-free headset (narrow-band, lower accuracy). */
  hands_free: boolean;
}

/** Payload of `live://level`, in dBFS. */
export interface AudioLevel {
  rms_db: number;
  peak_db: number;
}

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
  /** `null`: the system default microphone. */
  mic: MicChoice | null;
  /** The chosen microphone was missing: the default one was used (French). */
  mic_notice: string | null;
  correction: CorrectionMode;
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
    isStr(v.role) &&
    MODEL_ROLES.includes(v.role) &&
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
    (v.problem === null || isStr(v.problem)) &&
    typeof v.optional === "boolean"
  );
}

function isCleaningStatus(v: unknown): v is CleaningStatus {
  if (!isObj(v)) return false;
  if (v.state === "llm") return isStr(v.model) && isStr(v.placement);
  return v.state === "rules_only" && isStr(v.reason) && typeof v.missing === "boolean";
}

export function isCorrectionMode(v: unknown): v is CorrectionMode {
  return v === "raw" || v === "clean" || v === "rewrite";
}

function isMicChoice(v: unknown): v is MicChoice {
  return isObj(v) && isStr(v.id) && isStr(v.name);
}

export function isMicrophoneInfo(v: unknown): v is MicrophoneInfo {
  return (
    isObj(v) &&
    isStr(v.id) &&
    isStr(v.name) &&
    typeof v.is_default === "boolean" &&
    typeof v.hands_free === "boolean"
  );
}

export function isAudioLevel(v: unknown): v is AudioLevel {
  return isObj(v) && isNum(v.rms_db) && isNum(v.peak_db);
}

function isEngineStatus(v: unknown): v is EngineStatus {
  if (!isObj(v)) return false;
  switch (v.state) {
    case "idle":
      return true;
    case "loading":
      return isNum(v.step) && isNum(v.total) && (v.current === null || isStr(v.current));
    case "ready":
      return Array.isArray(v.models) && v.models.every(isModelPick) && isCleaningStatus(v.cleaning);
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
    (v.last_error === null || isStr(v.last_error)) &&
    (v.mic === null || isMicChoice(v.mic)) &&
    (v.mic_notice === null || isStr(v.mic_notice)) &&
    isCorrectionMode(v.correction)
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

/** Level meter: 0 (silence, -60 dBFS and below) to 1 (full scale). */
export function levelFraction(db: number): number {
  return Math.min(1, Math.max(0, (db + 60) / 60));
}

/** The microphone is too quiet to be understood well (peak below -40 dBFS). */
export const QUIET_PEAK_DB = -40;

/** The device the dictation will open: the chosen one, or the default one. */
export function selectedMicrophone(
  microphones: MicrophoneInfo[] | null,
  value: MicChoice | null,
): MicrophoneInfo | undefined {
  const list = microphones ?? [];
  return value === null ? list.find((m) => m.is_default) : list.find((m) => m.id === value.id);
}

/** Whether a session is running (or starting / finishing). */
export function sessionActive(status: LiveStatus | null): boolean {
  return status !== null && (status.session.state !== "idle" || status.start_pending);
}
