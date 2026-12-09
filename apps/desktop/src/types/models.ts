// TypeScript mirror of the « Modèles » screen JSON: `ta-models` types
// (hardware, calibration, memory plan, local model state) and the Tauri
// commands of `src-tauri/src/lab.rs` and `src-tauri/src/models.rs`.
//
// Everything that comes from the calibration is typed loosely on purpose
// (optional fields, string unions open to unknown values): the calibration
// rules evolve, and the screen must render whatever it receives. Keep all
// these types in this single file so they are easy to realign.

import type { LanguageProfile } from "./core";

// ---------------------------------------------------------------- hardware

export type GpuVendor = "nvidia" | "amd" | "intel" | "apple" | "other";
export type Backend = "cpu" | "metal" | "cuda" | "vulkan";
export type DiskKind = "ssd" | "hdd" | "unknown";

export interface GpuInfo {
  vendor?: GpuVendor | string;
  name?: string;
  vram_total_mb?: number;
  vram_free_mb?: number | null;
  unified_memory?: boolean;
  backends?: (Backend | string)[];
  source?: string;
  /** NVIDIA CUDA compute capability (NVML), e.g. 6.1 for Pascal. */
  compute_capability?: ComputeCapability | null;
}

export interface ComputeCapability {
  major: number;
  minor: number;
}

export interface DiskInfo {
  path?: string;
  mount_point?: string;
  kind?: DiskKind | string;
  total_mb?: number;
  available_mb?: number;
}

export interface HardwareInfo {
  os?: string;
  arch?: string;
  gpus?: GpuInfo[];
  ram_total_mb?: number;
  ram_available_mb?: number;
  cpu_cores?: number;
  cpu_threads?: number;
  models_disk?: DiskInfo | null;
  /** Detection diagnostics, in French. */
  notes?: string[];
}

export interface MemoryBudget {
  vram_mb?: number;
  /** Total RAM minus the system reserve. */
  ram_mb?: number;
  gpu_backends?: string[];
  unified_memory?: boolean;
  /** RAM free when probed (warnings only). */
  ram_available_mb?: number | null;
  gpu_compute_capability?: ComputeCapability | null;
}

// ------------------------------------------------------------- calibration

export type Tier = "light" | "balanced" | "quality";
export type PlanRole = "live_stt" | "cleaning" | "final_stt" | "summary";
export type Speed = "fast" | "medium" | "slow" | "very_slow" | "unavailable";

export type PlannedPlacement =
  | { kind: "gpu" }
  | { kind: "hybrid"; gpu_layers?: number; cpu_moe_layers?: number }
  | { kind: "cpu" }
  | { kind: "cpu_mmap" }
  | { kind: "does_not_fit" }
  | { kind: string; [key: string]: unknown };

export interface ModelPlacement {
  id?: string;
  name?: string;
  role?: PlanRole | string;
  placement?: PlannedPlacement;
  vram_mb?: number;
  ram_mb?: number;
  gpu_compatible?: boolean;
  cpu_friendly?: boolean;
  warnings?: string[];
}

export interface PlacementPlan {
  phase?: "live" | "post_meeting" | string;
  vram_budget_mb?: number;
  ram_budget_mb?: number;
  models?: ModelPlacement[];
}

export interface PhasedPlan {
  live?: PlacementPlan;
  post_meeting?: PlacementPlan;
}

export interface Estimate {
  /** 1 (basic) to 5 (best). */
  quality?: number;
  live?: Speed | string | null;
  summary?: Speed | string;
}

export interface RoleChoice {
  role?: PlanRole | string;
  model_id?: string;
  model_name?: string;
}

/**
 * `ta_models::Configuration`. Always 3 entries (light, balanced, quality);
 * balanced is always available and recommended. An unavailable tier (same
 * models as a better ranked one, `same_as`) carries a French reason and is
 * shown greyed, not as a choice.
 */
export interface Configuration {
  tier?: Tier | string;
  recommended?: boolean;
  choices?: RoleChoice[];
  plan?: PhasedPlan;
  estimate?: Estimate;
  /** Steps down taken to fit the machine, in French. */
  downgrades?: string[];
  /** Machine-level warnings in French (close applications, GPU without bf16…). */
  warnings?: string[];
  /** `false`: not to be offered as a choice (reason in `unavailable_reason`). */
  available?: boolean;
  /** The tier this one collapsed into, when unavailable. */
  same_as?: Tier | string | null;
  unavailable_reason?: string | null;
}

/** `lab_test_pc` result (`lab-report.json`). */
export interface LabReport {
  version?: number;
  tested_at?: number;
  profile?: LanguageProfile;
  models_dir?: string;
  hardware?: HardwareInfo;
  budget?: MemoryBudget;
  configurations?: Configuration[];
}

export interface ChosenModel {
  role: string;
  model_id: string;
  model_name?: string;
}

/** `lab_choose_configuration` result (`model-config.json`). */
export interface ChosenConfiguration {
  version?: number;
  tier: string;
  profile?: LanguageProfile;
  chosen_at?: number;
  models: ChosenModel[];
  configuration?: Configuration;
}

/** `lab_state` result. */
export interface LabState {
  report: LabReport | null;
  chosen: ChosenConfiguration | null;
}

// ------------------------------------------------------------------ models

export type ModelKind =
  | "asr_streaming"
  | "asr_batch"
  | "vad"
  | "diarization_segmentation"
  | "speaker_embedding"
  | "llm";

export type ModelState =
  | { state: "absent" }
  | { state: "partial"; downloaded_bytes: number; expected_bytes: number | null }
  | { state: "present"; verified: boolean }
  | { state: "corrupt"; reason: string };

export interface ModelLocalStatus {
  model_id: string;
  state: ModelState;
  size_on_disk: number;
}

export type JobKind = "download" | "verify" | "delete";

export interface ModelRow {
  id: string;
  name: string;
  kind: ModelKind | string;
  roles: string[];
  catalog_status: "candidate" | "default" | string;
  license: string;
  license_url: string | null;
  license_verified: boolean;
  commercial_use: boolean;
  attribution: string | null;
  gated: boolean;
  page_url: string | null;
  size_bytes: number | null;
  size_is_estimate: boolean;
  downloadable: boolean;
  pinned: boolean;
  local: ModelLocalStatus;
  job: JobKind | null;
}

export interface ModelsDir {
  path: string;
  from_env: boolean;
}

export interface ModelsOverview {
  models_dir: ModelsDir;
  disk_free_bytes: number | null;
  models: ModelRow[];
}

export type ModelErrorKind =
  | "insufficient_space"
  | "network"
  | "http"
  | "checksum"
  | "host_not_allowed"
  | "no_source"
  | "disk"
  | "busy"
  | "unknown_model"
  | "cancelled"
  | "other";

export interface ModelError {
  kind: ModelErrorKind | string;
  message: string;
  needed_bytes?: number;
  available_bytes?: number;
  http_status?: number;
}

/** Payload of the `models://progress` event. */
export interface DownloadProgress {
  model_id: string;
  file: string;
  file_index: number;
  file_count: number;
  downloaded: number;
  total: number | null;
  bytes_per_sec: number;
  fraction: number | null;
}

export type DownloadOutcome =
  | { outcome: "done"; resumed: boolean; unpinned: boolean }
  | { outcome: "cancelled" }
  | { outcome: "error"; error: ModelError };

/** Payload of the `models://finished` event. */
export type DownloadFinished = DownloadOutcome & { model_id: string };

export const PROGRESS_EVENT = "models://progress";
export const FINISHED_EVENT = "models://finished";
