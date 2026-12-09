// Pure view logic of the « Modèles » screen: turns the calibration JSON and
// the model rows into display-ready values. Defensive on purpose: every
// calibration field may be missing or carry an unknown value.

import type { MessageKey } from "@/i18n/messages";
import type { TFunction } from "@/lib/preferences";
import type {
  Configuration,
  HardwareInfo,
  MemoryBudget,
  ModelError,
  ModelPlacement,
  ModelRow,
  ModelState,
  PlannedPlacement,
} from "@/types/models";

const MIB = 1024 * 1024;

// ------------------------------------------------------------- formatting

/** Locale-aware number with at most `digits` decimals ("1,5" in French). */
function num(value: number, locale: string, digits = 1): string {
  return new Intl.NumberFormat(locale, { maximumFractionDigits: digits }).format(value);
}

/** Bytes as "1,5 Go" / "850 Mo" (binary units, like the Rust side). */
export function formatBytes(bytes: number | null | undefined, locale = "fr"): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes) || bytes < 0) return "?";
  const fr = locale.startsWith("fr");
  const units = fr ? ["o", "Ko", "Mo", "Go", "To"] : ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let i = 0;
  while (value >= 1024 && i < units.length - 1) {
    value /= 1024;
    i += 1;
  }
  return `${num(value, locale, i >= 3 ? 1 : 0)} ${units[i]}`;
}

/** Megabytes (as reported by `ta-models`) as "8 Go". */
export function formatMb(mb: number | null | undefined, locale = "fr"): string {
  if (mb === null || mb === undefined || !Number.isFinite(mb)) return "?";
  return formatBytes(mb * MIB, locale);
}

/** Remaining time as "45 s", "3 min", "1 h 05". */
export function formatDuration(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "?";
  const s = Math.round(seconds);
  if (s < 60) return `${s} s`;
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min`;
  const h = Math.floor(m / 60);
  return `${h} h ${String(m % 60).padStart(2, "0")}`;
}

export function formatDate(unixSeconds: number | undefined, locale = "fr"): string {
  if (!unixSeconds) return "?";
  return new Intl.DateTimeFormat(locale, { dateStyle: "long", timeStyle: "short" }).format(
    new Date(unixSeconds * 1000),
  );
}

/** Whether `key` exists in the dictionary (unknown enum values fall back to raw text). */
function tr(t: TFunction, key: string, fallback: string): string {
  const out = t(key as MessageKey);
  return out === undefined || out === key ? fallback : out;
}

// --------------------------------------------------------------- hardware

export interface HardwareLine {
  id: "gpu" | "vram" | "ram" | "cpu" | "disk";
  label: string;
  value: string;
  muted?: boolean;
}

/** Plain-French lines describing the machine. */
export function describeHardware(hw: HardwareInfo | undefined, t: TFunction, locale = "fr"): HardwareLine[] {
  const lines: HardwareLine[] = [];
  const unknown = t("lab.hw.unknown");
  const gpus = Array.isArray(hw?.gpus) ? hw.gpus : [];
  const gpu = gpus[0];
  if (!gpu) {
    lines.push({ id: "gpu", label: t("lab.hw.gpu"), value: t("lab.hw.noGpu"), muted: true });
  } else {
    const backends = Array.isArray(gpu.backends) ? gpu.backends : [];
    const unusable = backends.length === 0 || (gpu.vram_total_mb ?? 0) < 2048;
    const name = gpu.name ?? unknown;
    lines.push({
      id: "gpu",
      label: t("lab.hw.gpu"),
      value: unusable ? `${name} — ${t("lab.hw.gpuUnused")}` : name,
      muted: unusable,
    });
    const total = formatMb(gpu.vram_total_mb, locale);
    lines.push({
      id: "vram",
      label: t("lab.hw.vram"),
      value:
        typeof gpu.vram_free_mb === "number"
          ? t("lab.hw.vramValue", { total, free: formatMb(gpu.vram_free_mb, locale) })
          : total,
    });
  }
  lines.push({
    id: "ram",
    label: t("lab.hw.ram"),
    value:
      typeof hw?.ram_available_mb === "number"
        ? t("lab.hw.ramValue", {
            total: formatMb(hw.ram_total_mb, locale),
            free: formatMb(hw.ram_available_mb, locale),
          })
        : formatMb(hw?.ram_total_mb, locale),
  });
  if (typeof hw?.cpu_cores === "number") {
    lines.push({
      id: "cpu",
      label: t("lab.hw.cpu"),
      value: t("lab.hw.cpuValue", { cores: hw.cpu_cores, threads: hw.cpu_threads ?? hw.cpu_cores }),
    });
  }
  const disk = hw?.models_disk;
  lines.push({
    id: "disk",
    label: t("lab.hw.disk"),
    value: disk
      ? t("lab.hw.diskValue", {
          kind: tr(t, `lab.hw.disk.${disk.kind ?? "unknown"}`, t("lab.hw.disk.unknown")),
          free: formatMb(disk.available_mb, locale),
          total: formatMb(disk.total_mb, locale),
        })
      : t("lab.hw.diskUnknown"),
    muted: !disk,
  });
  return lines;
}

export function describeBudget(budget: MemoryBudget | undefined, t: TFunction, locale = "fr"): string | null {
  if (typeof budget?.vram_mb !== "number" && typeof budget?.ram_mb !== "number") return null;
  return t("lab.hw.budget", { vram: formatMb(budget?.vram_mb ?? 0, locale), ram: formatMb(budget?.ram_mb ?? 0, locale) });
}

// ------------------------------------------------------------ calibration

export interface ModelChoiceView {
  role: string;
  roleLabel: string;
  modelId: string;
  name: string;
  /** Where the model runs, in plain French (absent when not planned). */
  placement: string | null;
  /** The model does not fit or runs from the disk. */
  placementWarning: boolean;
}

export interface ConfigurationView {
  tier: string;
  label: string;
  hint: string | null;
  recommended: boolean;
  available: boolean;
  unavailableReason: string | null;
  /** Label of the tier this one collapsed into, when unavailable. */
  sameAs: string | null;
  quality: number | null;
  qualityLabel: string | null;
  liveSpeed: string | null;
  summarySpeed: string | null;
  models: ModelChoiceView[];
  downgrades: string[];
  /** Placement warnings of this configuration's models. */
  warnings: string[];
  /** Machine-level warnings (shown once, next to the hardware). */
  machineWarnings: string[];
}

const strings = (v: unknown): string[] =>
  Array.isArray(v) ? v.filter((x): x is string => typeof x === "string" && x.length > 0) : [];

export function placementLabel(p: PlannedPlacement | undefined, t: TFunction): string | null {
  if (!p || typeof p.kind !== "string") return null;
  if (p.kind === "hybrid") {
    const moe = typeof p.cpu_moe_layers === "number" && p.cpu_moe_layers > 0;
    return t(moe ? "placement.hybrid_moe" : "placement.hybrid");
  }
  return tr(t, `placement.${p.kind}`, p.kind);
}

function placements(c: Configuration): ModelPlacement[] {
  const live = c.plan?.live?.models;
  const post = c.plan?.post_meeting?.models;
  return [...(Array.isArray(live) ? live : []), ...(Array.isArray(post) ? post : [])];
}

/** Display-ready view of one configuration; `null` when it has no tier. */
export function configurationView(c: Configuration | null | undefined, t: TFunction): ConfigurationView | null {
  if (!c || typeof c !== "object" || typeof c.tier !== "string") return null;
  const tier = c.tier;
  const planned = placements(c);
  const choices = Array.isArray(c.choices) ? c.choices : [];
  const models: ModelChoiceView[] = choices
    .filter((ch) => ch && typeof ch.model_id === "string")
    .map((ch) => {
      const role = typeof ch.role === "string" ? ch.role : "";
      const p = planned.find((m) => m.id === ch.model_id && (!m.role || m.role === role))?.placement;
      return {
        role,
        roleLabel: tr(t, `role.${role}`, role),
        modelId: ch.model_id as string,
        name: ch.model_name || (ch.model_id as string),
        placement: placementLabel(p, t),
        placementWarning: p?.kind === "does_not_fit" || p?.kind === "cpu_mmap",
      };
    });
  const quality =
    typeof c.estimate?.quality === "number" ? Math.min(5, Math.max(1, Math.round(c.estimate.quality))) : null;
  const speed = (s: unknown): string | null =>
    typeof s === "string" ? tr(t, `speed.${s}`, s) : s === null ? t("speed.none") : null;
  const machineWarnings = strings(c.warnings);
  const warnings = [...new Set(planned.flatMap((m) => strings(m.warnings)))].filter(
    (w) => !machineWarnings.includes(w),
  );
  const available = c.available !== false;
  return {
    tier,
    label: tr(t, `tier.${tier}`, tier),
    hint: tr(t, `tier.${tier}.hint`, "") || null,
    recommended: c.recommended === true,
    available,
    unavailableReason: available
      ? null
      : typeof c.unavailable_reason === "string" && c.unavailable_reason
        ? c.unavailable_reason
        : t("lab.unavailable"),
    sameAs: !available && typeof c.same_as === "string" ? tr(t, `tier.${c.same_as}`, c.same_as) : null,
    quality,
    qualityLabel: quality === null ? null : t(`quality.${quality}` as MessageKey),
    liveSpeed: c.estimate && "live" in c.estimate ? speed(c.estimate.live) : null,
    summarySpeed: speed(c.estimate?.summary),
    models,
    downgrades: strings(c.downgrades),
    warnings,
    machineWarnings,
  };
}

/** Views of every renderable configuration, in the received order. */
export function configurationViews(list: unknown, t: TFunction): ConfigurationView[] {
  if (!Array.isArray(list)) return [];
  return list
    .map((c) => configurationView(c as Configuration, t))
    .filter((v): v is ConfigurationView => v !== null);
}

/** Machine-level warnings of every configuration, without duplicates. */
export function machineWarnings(views: ConfigurationView[]): string[] {
  return [...new Set(views.flatMap((v) => v.machineWarnings))];
}

/** The tier to highlight: the recommended one if available, else the first available. */
export function recommendedTier(views: ConfigurationView[]): string | null {
  return (views.find((v) => v.recommended && v.available) ?? views.find((v) => v.available))?.tier ?? null;
}

// ----------------------------------------------------------------- models

/** Completed fraction of a partial model, when the expected size is known. */
export function partialFraction(state: ModelState, sizeBytes: number | null): number | null {
  if (state.state !== "partial") return null;
  const expected = state.expected_bytes ?? sizeBytes;
  if (!expected) return null;
  return Math.min(1, state.downloaded_bytes / expected);
}

export type StateTone = "muted" | "progress" | "ok" | "warn" | "error";

export function stateBadge(row: ModelRow, t: TFunction): { label: string; tone: StateTone } {
  const s = row.local.state;
  switch (s.state) {
    case "present":
      return s.verified
        ? { label: t("state.present"), tone: "ok" }
        : { label: t("state.presentUnverified"), tone: "ok" };
    case "partial": {
      const f = partialFraction(s, row.size_bytes);
      return f === null
        ? { label: t("state.partialNoPercent"), tone: "progress" }
        : { label: t("state.partial", { percent: `${Math.floor(f * 100)} %` }), tone: "progress" };
    }
    case "corrupt":
      return { label: t("state.corrupt"), tone: "error" };
    default:
      return { label: t("state.absent"), tone: "muted" };
  }
}

/** Bytes still to download for `ids` (present models count for nothing). */
export function bytesToDownload(rows: ModelRow[], ids: string[]): number {
  return ids.reduce((sum, id) => {
    const row = rows.find((r) => r.id === id);
    if (!row || row.local.state.state === "present") return sum;
    const done = row.local.state.state === "partial" ? row.local.state.downloaded_bytes : 0;
    return sum + Math.max(0, (row.size_bytes ?? 0) - done);
  }, 0);
}

/** Rows to list: the chosen configuration's models first, or everything. */
export function visibleRows(rows: ModelRow[], chosenIds: string[], showAll: boolean): ModelRow[] {
  const chosen = chosenIds
    .map((id) => rows.find((r) => r.id === id))
    .filter((r): r is ModelRow => r !== undefined);
  if (!showAll) return chosen;
  return [...chosen, ...rows.filter((r) => !chosenIds.includes(r.id))];
}

/** French explanation of a model error (plus the technical detail apart). */
export function errorText(err: ModelError, t: TFunction, locale = "fr"): { text: string; detail: string | null } {
  let text: string;
  if (err.kind === "insufficient_space") {
    text =
      typeof err.needed_bytes === "number" && typeof err.available_bytes === "number"
        ? t("error.insufficient_space", {
            needed: formatBytes(err.needed_bytes, locale),
            available: formatBytes(err.available_bytes, locale),
          })
        : t("error.insufficient_space_nosize");
  } else if (err.kind === "http") {
    text = t("error.http", { status: err.http_status ?? "?" });
  } else {
    text = tr(t, `error.${err.kind}`, t("error.other"));
  }
  return { text, detail: err.message ? t("error.detail", { message: err.message }) : null };
}
