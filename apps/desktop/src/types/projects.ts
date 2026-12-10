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

export interface ProjectSynthesis {
  overview: string;
  themes: Theme[];
  outline: OutlineItem[];
  generated_at: string;
  source_ids: string[];
  fallback: boolean;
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
