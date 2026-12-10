// Settings of the real dictation shown in the Dictation panel: microphone
// choice (with a warning for Bluetooth hands-free headsets), input level
// meter, correction mode (mockup: Brut / Propre / Reformulé) and the state of
// the local AI cleaning.

import { RefreshCw, Sparkles, TriangleAlert } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/misc";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import {
  AVAILABLE_CORRECTION_MODES,
  type AudioLevel,
  CORRECTION_MODES,
  type CorrectionMode,
  type EngineStatus,
  type MicChoice,
  type MicrophoneInfo,
  type ModelPresence,
  QUIET_PEAK_DB,
  isCorrectionMode,
  levelFraction,
  selectedMicrophone,
} from "@/lib/liveSession";
import { useT } from "@/lib/preferences";
import { cn } from "@/lib/utils";

/** Select value of the system default microphone. */
const DEFAULT_MIC = "__default__";

export interface MicPickerProps {
  microphones: MicrophoneInfo[] | null;
  /** Saved choice; `null`: the system default. */
  value: MicChoice | null;
  /** The chosen microphone was missing at the last start (French, from Rust). */
  notice: string | null;
  disabled?: boolean;
  onChange(mic: MicChoice | null): void;
  onRefresh?(): void;
  /** Warning shown for a Bluetooth hands-free headset (default: the dictation's). */
  handsFreeText?: string;
}

export function MicPicker({
  microphones,
  value,
  notice,
  disabled,
  onChange,
  onRefresh,
  handsFreeText,
}: MicPickerProps) {
  const t = useT();
  const id = useId();
  const list = microphones ?? [];
  const defaultMic = list.find((m) => m.is_default);
  const absent = value !== null && !list.some((m) => m.id === value.id);
  const selected = selectedMicrophone(microphones, value);

  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between gap-2">
        <Label htmlFor={`${id}-mic`}>{t("liveSession.mic")}</Label>
        {onRefresh && (
          <Button
            variant="ghost"
            size="icon"
            className="size-8"
            onClick={onRefresh}
            title={t("liveSession.mic.refresh")}
            aria-label={t("liveSession.mic.refresh")}
          >
            <RefreshCw aria-hidden />
          </Button>
        )}
      </div>
      <Select
        value={value?.id ?? DEFAULT_MIC}
        disabled={disabled}
        onValueChange={(v) => {
          if (v === DEFAULT_MIC) return onChange(null);
          const mic = list.find((m) => m.id === v);
          if (mic) onChange({ id: mic.id, name: mic.name });
        }}
      >
        <SelectTrigger id={`${id}-mic`} className="[&>span]:min-w-0 [&>span]:truncate">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          <SelectItem value={DEFAULT_MIC}>
            {defaultMic
              ? t("liveSession.mic.defaultNamed", { name: defaultMic.name })
              : t("liveSession.mic.default")}
          </SelectItem>
          {list.map((m) => (
            <SelectItem key={m.id} value={m.id}>
              {m.name}
            </SelectItem>
          ))}
          {absent && value && (
            <SelectItem value={value.id}>{t("liveSession.mic.absent", { name: value.name })}</SelectItem>
          )}
        </SelectContent>
      </Select>
      {microphones !== null && list.length === 0 && (
        <p className="text-xs text-muted-foreground">{t("liveSession.mic.none")}</p>
      )}
      {selected?.hands_free && (
        <p className="flex gap-2 rounded-lg bg-amber-soft px-3 py-2 text-xs leading-snug" role="note">
          <TriangleAlert className="mt-px size-3.5 shrink-0 text-amber" aria-hidden />
          {handsFreeText ?? t("liveSession.mic.handsFree")}
        </p>
      )}
      {notice && (
        <p className="flex gap-2 text-xs leading-snug text-destructive" role="status">
          <TriangleAlert className="mt-px size-3.5 shrink-0" aria-hidden />
          {notice}
        </p>
      )}
    </div>
  );
}

/** Levels kept to judge "too quiet": about two seconds. */
const RECENT_LEVELS = 20;

/** Live input level while listening, with a hint when it is too quiet. */
export function LevelMeter({ level }: { level: AudioLevel | null }) {
  const t = useT();
  const [peaks, setPeaks] = useState<number[]>([]);
  useEffect(() => {
    if (level === null) setPeaks([]);
    else setPeaks((p) => [...p, level.peak_db].slice(-RECENT_LEVELS));
  }, [level]);
  if (level === null) return null;
  const loudest = Math.max(...peaks, level.peak_db);
  const quiet = peaks.length >= RECENT_LEVELS && loudest < QUIET_PEAK_DB;
  return (
    <div className="space-y-1.5">
      <div className="flex items-center justify-between text-xs text-muted-foreground">
        <span>{t("liveSession.level")}</span>
        <span className="tabular-nums">{Math.round(level.peak_db)} dB</span>
      </div>
      <div
        className="relative h-2 overflow-hidden rounded-full bg-muted"
        role="meter"
        aria-label={t("liveSession.level")}
        aria-valuemin={-60}
        aria-valuemax={0}
        aria-valuenow={Math.round(Math.max(-60, level.rms_db))}
      >
        <div
          className={cn("h-full rounded-full transition-[width] duration-100", quiet ? "bg-amber" : "bg-cleaned")}
          style={{ width: `${levelFraction(level.rms_db) * 100}%` }}
        />
        <div
          className="absolute top-0 h-full w-0.5 bg-foreground/50"
          style={{ left: `${levelFraction(level.peak_db) * 100}%` }}
        />
      </div>
      <p className={cn("text-xs leading-snug", quiet ? "text-destructive" : "text-muted-foreground")}>
        {quiet ? t("liveSession.level.quiet") : t("liveSession.level.ok")}
      </p>
    </div>
  );
}

export interface CorrectionModesProps {
  value: CorrectionMode;
  onChange(mode: CorrectionMode): void;
  disabled?: boolean;
}

/** Pill selector Brut / Propre / Reformulé (the last one is not available yet). */
export function CorrectionModes({ value, onChange, disabled }: CorrectionModesProps) {
  const t = useT();
  const id = useId();
  return (
    <div className="space-y-2">
      <Label id={`${id}-label`}>{t("liveSession.correction")}</Label>
      <ToggleGroup
        type="single"
        value={value}
        aria-labelledby={`${id}-label`}
        disabled={disabled}
        onValueChange={(v) => {
          if (isCorrectionMode(v) && AVAILABLE_CORRECTION_MODES.includes(v)) onChange(v);
        }}
      >
        {CORRECTION_MODES.map((mode) => {
          const available = AVAILABLE_CORRECTION_MODES.includes(mode);
          return (
            <ToggleGroupItem
              key={mode}
              value={mode}
              disabled={!available}
              title={
                available
                  ? t(`liveSession.correction.${mode}Hint`)
                  : t("liveSession.correction.rewriteUnavailable")
              }
            >
              {t(`liveSession.correction.${mode}`)}
            </ToggleGroupItem>
          );
        })}
      </ToggleGroup>
      <p className="text-[13px] leading-snug text-muted-foreground">{t(`liveSession.correction.${value}Hint`)}</p>
    </div>
  );
}

export interface CleaningStateProps {
  engines: EngineStatus;
  models: ModelPresence[] | null;
  correction: CorrectionMode;
}

/** Whether the local AI cleaning runs, or the rules only and how to enable it. */
export function CleaningState({ engines, models, correction }: CleaningStateProps) {
  const t = useT();
  if (correction === "raw") return null;
  const optional = (models ?? []).filter((m) => m.optional);
  const missing = optional.some((m) => !m.present);
  const howTo = <p className="text-xs leading-snug text-muted-foreground">{t("liveSession.cleaning.howTo")}</p>;

  if (engines.state === "ready") {
    const c = engines.cleaning;
    if (c.state === "llm") {
      return (
        <p className="flex items-start gap-1.5 text-xs leading-snug">
          <Sparkles className="mt-px size-3.5 shrink-0 text-cleaned" aria-hidden />
          {t("liveSession.cleaning.llm", { model: c.model, placement: c.placement })}
        </p>
      );
    }
    return (
      <div className="space-y-1">
        <p className="text-xs leading-snug text-muted-foreground">
          {t("liveSession.cleaning.rules", { reason: c.reason })}
        </p>
        {(c.missing || missing) && howTo}
      </div>
    );
  }
  if (optional.length > 0 && !missing) {
    return <p className="text-xs leading-snug text-muted-foreground">{t("liveSession.cleaning.atLoad")}</p>;
  }
  return (
    <div className="space-y-1">
      <p className="text-xs leading-snug text-muted-foreground">{t("liveSession.cleaning.rulesShort")}</p>
      {missing && howTo}
    </div>
  );
}
