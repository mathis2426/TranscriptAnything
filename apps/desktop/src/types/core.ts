// TypeScript mirror of the JSON (serde) shapes of `crates/ta-core`.
//
// Rules followed by serde with the attributes used in ta-core:
// - `Option<T>` is serialised as `T | null` (the key is always present);
// - unit enum variants with `rename_all = "snake_case"` are plain strings;
// - `#[serde(tag = "...")]` enums are internally tagged objects;
// - newtypes (`SpeakerId(u32)`) are serialised as their inner value.
//
// Any change here must follow a contract change in ta-core (see CLAUDE.md).
// `src/fixtures/core.json` holds JSON produced by Rust; it is checked both by
// the Rust round-trip test in `src-tauri/src/lib.rs` and by `core.test.ts`.

// ---------------------------------------------------------------- audio.rs

export type Track = "mic" | "system" | "file";

// ----------------------------------------------------------------- lang.rs

/** `Lang`: `"fr"`, `"en"` or `{ "other": "de" }`. */
export type Lang = "fr" | "en" | { other: string };

export type LanguageProfile =
  | { kind: "fr_en_mixed" }
  | { kind: "french" }
  | { kind: "english" }
  /** `lang: null` lets the engine detect the language (batch only). */
  | { kind: "other"; lang: string | null };

export type LanguageProfileKind = LanguageProfile["kind"];

/** Mirror of `LanguageProfile::supports_live`. */
export function profileSupportsLive(profile: LanguageProfile): boolean {
  return profile.kind !== "other";
}

// ----------------------------------------------------------------- edit.rs

/** Half-open word range `[start, end)` in the verbatim. */
export interface WordSpan {
  start: number;
  end: number;
}

export type EditReason =
  | "self_repair"
  | "filler"
  | "repetition"
  | "voice_command"
  | "glossary"
  | "other";

/** `EditOp` is flattened into `Edit`, tagged by `op`. */
export type Edit =
  | { op: "delete"; span: WordSpan; reason: EditReason }
  | { op: "replace"; with: string[]; span: WordSpan; reason: EditReason };

// ----------------------------------------------------------- transcript.rs

export type SpeakerId = number;

export interface Speaker {
  id: SpeakerId;
  label: string;
  name: string | null;
  track: Track | null;
}

export interface Word {
  text: string;
  /** Seconds since the recording started. */
  t0: number;
  t1: number;
  confidence: number | null;
  lang: Lang | null;
}

export type SegmentState = "provisional" | "final" | "cleaned" | "sealed";

export interface Segment {
  id: number;
  /** Incremented on every revision: the UI ignores stale events. */
  rev: number;
  state: SegmentState;
  track: Track;
  speaker: SpeakerId | null;
  /** Verbatim words, the source of truth. */
  words: Word[];
  /** Number of leading words that will not change any more. */
  stable_len: number;
  edits: Edit[];
}

export type SourceKind =
  | { kind: "meeting" }
  | { kind: "dictation" }
  | { kind: "file"; path: string }
  | { kind: "url"; url: string };

export interface Chapter {
  title: string;
  t0: number;
  t1: number;
}

export interface ActionItem {
  what: string;
  owner: string | null;
  due: string | null;
  t: number | null;
}

export interface Summary {
  overview: string;
  key_points: string[];
  decisions: string[];
  actions: ActionItem[];
  open_questions: string[];
  /** Timed outline (absent in older JSON). */
  sections?: SummarySection[];
}

/** One part of the timed outline of a summary. */
export interface SummarySection {
  t0: number;
  t1: number;
  title: string;
  text: string;
}

/** Where the text comes from (`ta_core::transcript::Provenance`). */
export type Provenance =
  | { kind: "asr"; model: string }
  | { kind: "subtitles"; engine: string; automatic: boolean; lang: string };

export interface Transcript {
  id: string;
  title: string;
  source: SourceKind;
  /** RFC 3339 creation time. */
  created_at: string;
  duration: number;
  profile: LanguageProfile;
  speakers: Speaker[];
  segments: Segment[];
  chapters: Chapter[];
  summary: Summary | null;
  /** Absent in older JSON. */
  provenance?: Provenance;
}

// -------------------------------------------------------------- latency.rs

export type LatencyPreset = "instant" | "balanced" | "accurate";

export type CleaningMode =
  | "rules_live_llm_at_end"
  | "llm_per_sentence"
  | "llm_two_sentences";

export interface LiveParams {
  chunk_ms: number;
  end_silence_ms: number;
  max_utterance_s: number;
  show_unstable_tail: boolean;
  cleaning: CleaningMode;
  target_ttft_ms: number;
  target_finalization_ms: number;
}

/** Mirror of `LatencyPreset::slider_value`. */
export const PRESET_SLIDER_VALUE: Record<LatencyPreset, number> = {
  instant: 0,
  balanced: 0.5,
  accurate: 1,
};

// ------------------------------------------------------------------ job.rs

export type JobKind =
  | { kind: "transcribe_file"; path: string }
  | { kind: "transcribe_url"; url: string }
  | { kind: "meeting" }
  | { kind: "dictation" };

export interface JobRequest {
  kind: JobKind;
  profile: LanguageProfile;
  latency: LatencyPreset;
  diarize: boolean;
  summarize: boolean;
}

export type Stage =
  | "downloading"
  | "decoding"
  | "transcribing"
  | "diarizing"
  | "cleaning"
  | "summarizing"
  | "saving";

export type JobEvent =
  | { type: "progress"; job_id: string; stage: Stage; fraction: number }
  | { type: "segment_updated"; job_id: string; segment: Segment }
  | { type: "summary_ready"; job_id: string; summary: Summary }
  | { type: "completed"; job_id: string; transcript_id: string }
  | { type: "failed"; job_id: string; error: string }
  | { type: "warning"; job_id: string; t_ms: number; warning: JobWarning }
  | { type: "erase_previous_injection"; job_id: string; segment_id: number };

/** Mirror of `ta_core::job::JobWarning`. */
export type JobWarning =
  | { kind: "cleaning_deferred"; queue_len: number; threshold: number }
  | { kind: "cleaning_disabled"; queue_len: number; threshold: number }
  | { kind: "cleaning_resumed"; queue_len: number }
  | { kind: "engine_error"; pass: number; error: string }
  | { kind: "unsupported_audio"; sample_rate: number };

// ------------------------------------------------------- runtime guards
//
// Events come from Tauri (or from JSON files) as `unknown`; these guards check
// the shape before the UI trusts it.

type Obj = Record<string, unknown>;

const isObj = (v: unknown): v is Obj =>
  typeof v === "object" && v !== null && !Array.isArray(v);
const isStr = (v: unknown): v is string => typeof v === "string";
const isNum = (v: unknown): v is number =>
  typeof v === "number" && Number.isFinite(v);
const isUint = (v: unknown): v is number =>
  isNum(v) && Number.isInteger(v) && v >= 0;
const isBool = (v: unknown): v is boolean => typeof v === "boolean";
const nullable =
  <T>(guard: (v: unknown) => v is T) =>
  (v: unknown): v is T | null =>
    v === null || guard(v);
const oneOf =
  <T extends string>(values: readonly T[]) =>
  (v: unknown): v is T =>
    isStr(v) && (values as readonly string[]).includes(v);
const arrayOf =
  <T>(guard: (v: unknown) => v is T) =>
  (v: unknown): v is T[] =>
    Array.isArray(v) && v.every(guard);

export const isTrack = oneOf<Track>(["mic", "system", "file"]);
export const isSegmentState = oneOf<SegmentState>([
  "provisional",
  "final",
  "cleaned",
  "sealed",
]);
export const isEditReason = oneOf<EditReason>([
  "self_repair",
  "filler",
  "repetition",
  "voice_command",
  "glossary",
  "other",
]);
export const isLatencyPreset = oneOf<LatencyPreset>([
  "instant",
  "balanced",
  "accurate",
]);
export const isCleaningMode = oneOf<CleaningMode>([
  "rules_live_llm_at_end",
  "llm_per_sentence",
  "llm_two_sentences",
]);
export const isStage = oneOf<Stage>([
  "downloading",
  "decoding",
  "transcribing",
  "diarizing",
  "cleaning",
  "summarizing",
  "saving",
]);

export function isLang(v: unknown): v is Lang {
  return v === "fr" || v === "en" || (isObj(v) && isStr(v.other));
}

export function isLanguageProfile(v: unknown): v is LanguageProfile {
  if (!isObj(v)) return false;
  switch (v.kind) {
    case "fr_en_mixed":
    case "french":
    case "english":
      return true;
    case "other":
      return v.lang === null || isStr(v.lang);
    default:
      return false;
  }
}

export function isWordSpan(v: unknown): v is WordSpan {
  return isObj(v) && isUint(v.start) && isUint(v.end);
}

export function isEdit(v: unknown): v is Edit {
  if (!isObj(v) || !isWordSpan(v.span) || !isEditReason(v.reason)) return false;
  if (v.op === "delete") return true;
  return v.op === "replace" && arrayOf(isStr)(v.with);
}

export function isWord(v: unknown): v is Word {
  return (
    isObj(v) &&
    isStr(v.text) &&
    isNum(v.t0) &&
    isNum(v.t1) &&
    nullable(isNum)(v.confidence) &&
    nullable(isLang)(v.lang)
  );
}

export function isSegment(v: unknown): v is Segment {
  return (
    isObj(v) &&
    isUint(v.id) &&
    isUint(v.rev) &&
    isSegmentState(v.state) &&
    isTrack(v.track) &&
    nullable(isUint)(v.speaker) &&
    arrayOf(isWord)(v.words) &&
    isUint(v.stable_len) &&
    arrayOf(isEdit)(v.edits)
  );
}

export function isLiveParams(v: unknown): v is LiveParams {
  return (
    isObj(v) &&
    isUint(v.chunk_ms) &&
    isUint(v.end_silence_ms) &&
    isNum(v.max_utterance_s) &&
    isBool(v.show_unstable_tail) &&
    isCleaningMode(v.cleaning) &&
    isUint(v.target_ttft_ms) &&
    isUint(v.target_finalization_ms)
  );
}

function isActionItem(v: unknown): v is ActionItem {
  return (
    isObj(v) &&
    isStr(v.what) &&
    nullable(isStr)(v.owner) &&
    nullable(isStr)(v.due) &&
    nullable(isNum)(v.t)
  );
}

export function isSummary(v: unknown): v is Summary {
  return (
    isObj(v) &&
    isStr(v.overview) &&
    arrayOf(isStr)(v.key_points) &&
    arrayOf(isStr)(v.decisions) &&
    arrayOf(isActionItem)(v.actions) &&
    arrayOf(isStr)(v.open_questions) &&
    (v.sections === undefined || arrayOf(isSummarySection)(v.sections))
  );
}

function isSummarySection(v: unknown): v is SummarySection {
  return isObj(v) && isNum(v.t0) && isNum(v.t1) && isStr(v.title) && isStr(v.text);
}

export function isProvenance(v: unknown): v is Provenance {
  if (!isObj(v)) return false;
  switch (v.kind) {
    case "asr":
      return isStr(v.model);
    case "subtitles":
      return isStr(v.engine) && typeof v.automatic === "boolean" && isStr(v.lang);
    default:
      return false;
  }
}

function isSpeaker(v: unknown): v is Speaker {
  return (
    isObj(v) &&
    isUint(v.id) &&
    isStr(v.label) &&
    nullable(isStr)(v.name) &&
    nullable(isTrack)(v.track)
  );
}

function isSourceKind(v: unknown): v is SourceKind {
  if (!isObj(v)) return false;
  switch (v.kind) {
    case "meeting":
    case "dictation":
      return true;
    case "file":
      return isStr(v.path);
    case "url":
      return isStr(v.url);
    default:
      return false;
  }
}

function isChapter(v: unknown): v is Chapter {
  return isObj(v) && isStr(v.title) && isNum(v.t0) && isNum(v.t1);
}

export function isTranscript(v: unknown): v is Transcript {
  return (
    isObj(v) &&
    isStr(v.id) &&
    isStr(v.title) &&
    isSourceKind(v.source) &&
    isStr(v.created_at) &&
    isNum(v.duration) &&
    isLanguageProfile(v.profile) &&
    arrayOf(isSpeaker)(v.speakers) &&
    arrayOf(isSegment)(v.segments) &&
    arrayOf(isChapter)(v.chapters) &&
    nullable(isSummary)(v.summary) &&
    (v.provenance === undefined || isProvenance(v.provenance))
  );
}

export function isJobKind(v: unknown): v is JobKind {
  if (!isObj(v)) return false;
  switch (v.kind) {
    case "transcribe_file":
      return isStr(v.path);
    case "transcribe_url":
      return isStr(v.url);
    case "meeting":
    case "dictation":
      return true;
    default:
      return false;
  }
}

export function isJobRequest(v: unknown): v is JobRequest {
  return (
    isObj(v) &&
    isJobKind(v.kind) &&
    isLanguageProfile(v.profile) &&
    isLatencyPreset(v.latency) &&
    isBool(v.diarize) &&
    isBool(v.summarize)
  );
}

export function isJobEvent(v: unknown): v is JobEvent {
  if (!isObj(v) || !isStr(v.job_id)) return false;
  switch (v.type) {
    case "progress":
      return isStage(v.stage) && isNum(v.fraction);
    case "segment_updated":
      return isSegment(v.segment);
    case "summary_ready":
      return isSummary(v.summary);
    case "completed":
      return isStr(v.transcript_id);
    case "failed":
      return isStr(v.error);
    case "warning":
      return isNum(v.t_ms) && isObj(v.warning) && isStr(v.warning.kind);
    case "erase_previous_injection":
      return isUint(v.segment_id);
    default:
      return false;
  }
}
