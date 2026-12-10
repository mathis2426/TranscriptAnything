// Mirror of the project types of `ta-core::project`, `ta-store` and
// `src-tauri/src/project.rs` (JSON shapes of the Tauri commands).

import type { MissingModel } from "@/lib/summaryJob";

export type Anchor =
  | { kind: "time"; t: number }
  | { kind: "page"; page: number }
  | { kind: "heading"; title: string };

export interface SourceRef {
  source_id: string;
  anchor?: Anchor | null;
}

export interface KeyPoint {
  text: string;
  refs: SourceRef[];
}

export interface Theme {
  title: string;
  summary: string;
  points: KeyPoint[];
}

export interface OutlineItem {
  title: string;
  points: string[];
}

/** « Essentiel » / « Important » / « Bon à savoir ». */
export type Level = "essential" | "important" | "bonus";

export interface Compare {
  avoid: string;
  prefer: string;
}

/** A frame of a video (file in the project's frames folder). */
export interface Figure {
  source_id: string;
  t: number;
  file: string;
}

export interface Chapter {
  id: string;
  title: string;
  level: Level;
  score: number;
  takeaway: string;
  /** Sources that say it (« Dit par les 2 sources »). */
  source_ids: string[];
  principle: string;
  example: string;
  compare?: Compare | null;
  actions: string[];
  details: string[];
  /** Source chips (≤ 4). */
  refs: SourceRef[];
  /** Cited moments of videos (« changer » of the image). */
  moments: SourceRef[];
  figure?: Figure | null;
}

export interface Notion {
  label: string;
  chapter?: string | null;
  essential: boolean;
  children: string[];
}

export interface ConceptMap {
  center: string;
  notions: Notion[];
}

export interface ChecklistItem {
  id: string;
  text: string;
  chapter?: string | null;
  essential: boolean;
}

export interface SourceLine {
  source_id: string;
  title: string;
  gist: string;
  duration_s?: number | null;
}

export interface Course {
  tldr: string[];
  map: ConceptMap;
  chapters: Chapter[];
  together: string;
  checklist: ChecklistItem[];
  sources: SourceLine[];
}

export interface ProjectSynthesis {
  overview: string;
  themes: Theme[];
  outline: OutlineItem[];
  generated_at: string;
  source_ids: string[];
  fallback: boolean;
  /** The course sheet (absent in syntheses written before it). */
  course?: Course | null;
}

export type FigureChoice = { kind: "removed" } | ({ kind: "at" } & Figure);

/** The user's choices, kept across regenerations. */
export interface ProjectPrefs {
  /** "fast" | "balanced" | "quality"; null: automatic. */
  model: string | null;
  levels: Record<string, Level>;
  checked: string[];
  figures: Record<string, FigureChoice>;
}

export const emptyPrefs: ProjectPrefs = { model: null, levels: {}, checked: [], figures: {} };

/** One line of the model menu of a project. */
export interface ModelChoice {
  tier: "fast" | "balanced" | "quality";
  label: string;
  model_id: string;
  name: string;
  installed: boolean;
  size_mb: number | null;
  placement: string | null;
  minutes: number | null;
  selected: boolean;
}

/** « Par source »: summary and ideas of one source. */
export interface SourceNotes {
  source_id: string;
  title: string;
  overview: string;
  themes: Theme[];
}

export type SourceInput =
  | { kind: "youtube"; url: string }
  | { kind: "media"; path: string }
  | { kind: "transcript"; transcript_id: string }
  | { kind: "document"; path: string }
  | { kind: "web"; url: string };

export type SourceStatus = "queued" | "transcribing" | "summarizing" | "ready" | "error";

export interface ProjectSource {
  id: string;
  project_id: string;
  input: SourceInput;
  title: string;
  status: SourceStatus;
  error: string | null;
  transcript_id: string | null;
  document_id: string | null;
  has_themes: boolean;
  added_ms: number;
}

export interface ProjectItem {
  id: string;
  title: string;
  created_at: string;
  updated_ms: number;
  source_count: number;
  ready_count: number;
  has_synthesis: boolean;
}

export interface ProjectDetail {
  project: ProjectItem;
  sources: ProjectSource[];
  synthesis: ProjectSynthesis | null;
  stale: boolean;
  prefs?: ProjectPrefs;
}

export interface AddRequest {
  /** Links, one per line. */
  text?: string | null;
  paths?: string[];
  transcripts?: string[];
}

export interface Rejected {
  input: string;
  reason: string;
}

export interface AddOutcome {
  added: ProjectSource[];
  rejected: Rejected[];
}

export type QueueStep = "importing" | "reading" | "summarizing" | "themes" | "synthesis";

export interface QueueStatus {
  project_id: string | null;
  source_id: string | null;
  step: QueueStep | null;
  fraction: number | null;
  /** Pass of the course sheet (« Chapitre 2 sur 4… »). */
  detail?: string | null;
  waiting_for_model: boolean;
  message: string | null;
  missing: MissingModel[];
}

export interface ProjectChange {
  project_id: string;
}

export const PROJECT_CHANGED_EVENT = "project://changed";
export const PROJECT_QUEUE_EVENT = "project://queue";

export const idleQueue: QueueStatus = {
  project_id: null,
  source_id: null,
  step: null,
  fraction: null,
  waiting_for_model: false,
  message: null,
  missing: [],
};
