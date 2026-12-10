// « Une réunion » (Rust module `src-tauri/src/meeting`): payload of
// `meeting://status`, runtime guard, the `meeting_*` commands (Tauri or a
// simulated meeting in the browser preview) and small view helpers.

import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { type LanguageProfile, isLanguageProfile } from "@/types/core";
import { type MicChoice, type MicrophoneInfo, isMicrophoneInfo } from "./liveSession";

export const MEETING_STATUS_EVENT = "meeting://status";

export type MeetingPhase = "idle" | "recording" | "paused" | "transcribing" | "finished" | "failed" | "cancelled";

export type MeetingStep = "models" | "transcribe_mic" | "transcribe_system" | "save";

export const MEETING_STEPS: readonly MeetingStep[] = ["models", "transcribe_mic", "transcribe_system", "save"];

/** Mirror of `ta_audio::recorder::TrackStatus`. */
export interface TrackLevel {
  written_s: number;
  /** RMS of the last second, dBFS (-120: silence). */
  rms_dbfs: number;
  /** Peak absolute sample of the last second, linear. */
  peak: number;
}

/** Mirror of `meeting::MeetingStatus`. */
export interface MeetingStatus {
  phase: MeetingPhase;
  title: string | null;
  profile: LanguageProfile;
  elapsed_s: number;
  mic: TrackLevel;
  system: TrackLevel;
  mic_name: string | null;
  /** `null`: the sound of the computer is not recorded. */
  system_name: string | null;
  hands_free: boolean;
  step: MeetingStep | null;
  fraction: number | null;
  eta_s: number | null;
  segments: number;
  transcript_id: string | null;
  recording_dir: string | null;
  error: string | null;
  missing_models: boolean;
  notice: string | null;
  can_retry: boolean;
}

/** Mirror of `meeting::MeetingRequest`. */
export interface MeetingRequest {
  title: string | null;
  profile: LanguageProfile;
  mic: MicChoice | null;
}

const PHASES: readonly string[] = ["idle", "recording", "paused", "transcribing", "finished", "failed", "cancelled"];

function isObj(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}
const isNum = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);
const isStrOrNull = (v: unknown) => v === null || typeof v === "string";
const isNumOrNull = (v: unknown) => v === null || isNum(v);

function isTrackLevel(v: unknown): v is TrackLevel {
  return isObj(v) && isNum(v.written_s) && isNum(v.rms_dbfs) && isNum(v.peak);
}

export function isMeetingStatus(v: unknown): v is MeetingStatus {
  return (
    isObj(v) &&
    typeof v.phase === "string" &&
    PHASES.includes(v.phase) &&
    isStrOrNull(v.title) &&
    isLanguageProfile(v.profile) &&
    isNum(v.elapsed_s) &&
    isTrackLevel(v.mic) &&
    isTrackLevel(v.system) &&
    isStrOrNull(v.mic_name) &&
    isStrOrNull(v.system_name) &&
    typeof v.hands_free === "boolean" &&
    (v.step === null || (typeof v.step === "string" && (MEETING_STEPS as readonly string[]).includes(v.step))) &&
    isNumOrNull(v.fraction) &&
    isNumOrNull(v.eta_s) &&
    isNum(v.segments) &&
    isStrOrNull(v.transcript_id) &&
    isStrOrNull(v.recording_dir) &&
    isStrOrNull(v.error) &&
    typeof v.missing_models === "boolean" &&
    isStrOrNull(v.notice) &&
    typeof v.can_retry === "boolean"
  );
}

export const SILENT_TRACK: TrackLevel = { written_s: 0, rms_dbfs: -120, peak: 0 };

export function idleMeetingStatus(profile: LanguageProfile = { kind: "fr_en_mixed" }): MeetingStatus {
  return {
    phase: "idle",
    title: null,
    profile,
    elapsed_s: 0,
    mic: SILENT_TRACK,
    system: SILENT_TRACK,
    mic_name: null,
    system_name: null,
    hands_free: false,
    step: null,
    fraction: null,
    eta_s: null,
    segments: 0,
    transcript_id: null,
    recording_dir: null,
    error: null,
    missing_models: false,
    notice: null,
    can_retry: false,
  };
}

/** Recording or paused: the recording screen. */
export function isRecording(s: MeetingStatus): boolean {
  return s.phase === "recording" || s.phase === "paused";
}

/** `12:05`, `1:02:09`. */
export function formatElapsed(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s / 60) % 60);
  const ss = String(s % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${String(m).padStart(2, "0")}:${ss}`;
}

/** Linear peak → dBFS (-120 for silence). */
export function peakDb(peak: number): number {
  return peak <= 0 ? -120 : Math.max(-120, 20 * Math.log10(peak));
}

export type StepState = "done" | "active" | "pending" | "stopped";

/** Steps shown during the transcription (no « participants » step without system audio). */
export function meetingSteps(s: MeetingStatus): { step: MeetingStep; state: StepState }[] {
  const steps = MEETING_STEPS.filter((step) => step !== "transcribe_system" || s.system_name !== null);
  const current = s.step === null ? -1 : steps.indexOf(s.step);
  const over = s.phase === "finished";
  const stopped = s.phase === "failed" || s.phase === "cancelled";
  return steps.map((step, i) => ({
    step,
    state: over || i < current ? "done" : i === current ? (stopped ? "stopped" : "active") : "pending",
  }));
}

/** Default title: « Réunion du 10 décembre 2026 à 14:05 » (local time). */
export function defaultMeetingTitle(date: Date, lang: "fr" | "en"): string {
  const day = date.toLocaleDateString(lang === "fr" ? "fr-FR" : "en-GB", {
    day: "numeric",
    month: "long",
    year: "numeric",
  });
  const time = date.toLocaleTimeString(lang === "fr" ? "fr-FR" : "en-GB", { hour: "2-digit", minute: "2-digit" });
  return lang === "fr" ? `Réunion du ${day} à ${time}` : `Meeting of ${day} at ${time}`;
}

// ------------------------------------------------------------------ backend

/** What the screen needs from the back end (Tauri or the browser mock). */
export interface MeetingApi {
  demo: boolean;
  status(): Promise<MeetingStatus>;
  start(request: MeetingRequest): Promise<MeetingStatus>;
  pause(): Promise<MeetingStatus>;
  resume(): Promise<MeetingStatus>;
  stop(): Promise<MeetingStatus>;
  cancel(): Promise<MeetingStatus>;
  retry(): Promise<MeetingStatus>;
  /** Microphones of the « Micro » list (the dictation's `live_microphones`). */
  microphones(): Promise<MicrophoneInfo[]>;
  /** Subscribes to `meeting://status`; returns the unsubscribe function. */
  subscribe(cb: (status: MeetingStatus) => void): () => void;
}

function asStatus(v: unknown): MeetingStatus {
  if (!isMeetingStatus(v)) throw new Error("unexpected meeting status");
  return v;
}

export const tauriMeetingApi: MeetingApi = {
  demo: false,
  status: async () => asStatus(await invoke("meeting_status")),
  start: async (request) => asStatus(await invoke("meeting_start", { request })),
  pause: async () => asStatus(await invoke("meeting_pause")),
  resume: async () => asStatus(await invoke("meeting_resume")),
  stop: async () => asStatus(await invoke("meeting_stop")),
  cancel: async () => asStatus(await invoke("meeting_cancel")),
  retry: async () => asStatus(await invoke("meeting_retry")),
  microphones: async () => {
    const list = await invoke<unknown>("live_microphones");
    return Array.isArray(list) ? list.filter(isMicrophoneInfo) : [];
  },
  subscribe: (cb) => {
    let disposed = false;
    let un: (() => void) | null = null;
    listen(MEETING_STATUS_EVENT, (e) => {
      if (isMeetingStatus(e.payload)) cb(e.payload);
    })
      .then((u) => (disposed ? u() : (un = u)))
      .catch(() => undefined);
    return () => {
      disposed = true;
      un?.();
    };
  },
};

/** Browser preview: the simulated meeting loads on first use only. */
function lazyMockApi(): MeetingApi {
  let mock: Promise<MeetingApi> | null = null;
  const get = () => {
    mock ??= import("./meetingMock").then((m) => m.createMockMeetingApi());
    return mock;
  };
  return {
    demo: true,
    status: async () => (await get()).status(),
    start: async (r) => (await get()).start(r),
    pause: async () => (await get()).pause(),
    resume: async () => (await get()).resume(),
    stop: async () => (await get()).stop(),
    cancel: async () => (await get()).cancel(),
    retry: async () => (await get()).retry(),
    microphones: async () => (await get()).microphones(),
    subscribe: (cb) => {
      let un: (() => void) | null = null;
      let disposed = false;
      void get().then((m) => {
        if (!disposed) un = m.subscribe(cb);
      });
      return () => {
        disposed = true;
        un?.();
      };
    },
  };
}

export const meetingApi: MeetingApi = isTauri() ? tauriMeetingApi : lazyMockApi();
