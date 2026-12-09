// Mirror of the library types of `ta-store`, `ta-export` and
// `src-tauri/src/library.rs` (JSON shapes of the Tauri commands).

import type { LanguageProfile, SourceKind, SpeakerId, Transcript } from "./core";

export type Origin = "dictation" | "import" | "meeting";

export const ORIGINS: readonly Origin[] = ["dictation", "import", "meeting"];

export interface LibraryItem {
  id: string;
  title: string;
  origin: Origin;
  source: SourceKind;
  /** RFC 3339. */
  created_at: string;
  /** Seconds. */
  duration: number;
  profile: LanguageProfile;
  segment_count: number;
  speaker_count: number;
  has_summary: boolean;
  has_audio: boolean;
  preview: string;
}

export interface StoredTranscript {
  item: LibraryItem;
  transcript: Transcript;
  audio_path: string | null;
}

export type SortOrder = "newest" | "oldest" | "title" | "longest";

export interface ListQuery {
  origin?: Origin | null;
  sort?: SortOrder;
  limit?: number;
  offset?: number;
}

export interface OriginCounts {
  all: number;
  dictation: number;
  import: number;
  meeting: number;
}

export interface Page {
  items: LibraryItem[];
  total: number;
  offset: number;
  limit: number;
  counts: OriginCounts;
}

/** Character range (Unicode code points, as `Array.from` indexes them). */
export interface Highlight {
  start: number;
  end: number;
}

export interface SearchQuery {
  text: string;
  origin?: Origin | null;
  limit?: number;
  hits_per_item?: number;
}

export interface SegmentHit {
  index: number;
  segment_id: number;
  t0: number | null;
  speaker: SpeakerId | null;
  snippet: string;
  highlights: Highlight[];
}

export interface SearchResult {
  item: LibraryItem;
  title_highlights: Highlight[];
  hit_count: number;
  hits: SegmentHit[];
}

export interface DeleteOutcome {
  deleted: boolean;
  audio_removed: boolean;
}

export type ExportFormat = "markdown" | "txt" | "srt" | "vtt" | "json";

export const EXPORT_FORMATS: readonly ExportFormat[] = ["markdown", "txt", "srt", "vtt", "json"];

export const EXPORT_EXTENSION: Record<ExportFormat, string> = {
  markdown: "md",
  txt: "txt",
  srt: "srt",
  vtt: "vtt",
  json: "json",
};

export interface ExportOptions {
  layer?: "clean" | "verbatim";
  lang?: "fr" | "en";
}

export interface LibrarySettings {
  save_dictations: boolean;
}

/** Payload of `library://changed`. */
export interface LibraryChange {
  kind: "saved" | "renamed" | "deleted";
  id: string;
}

export const CHANGED_EVENT = "library://changed";
