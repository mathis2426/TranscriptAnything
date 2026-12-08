// Live controls: language profile picker and latency slider (doc 06, §2.1 and §2.4).

import { Info } from "lucide-react";
import { useId } from "react";
import { Card, Input, Label, Separator } from "@/components/ui/misc";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Slider } from "@/components/ui/slider";
import { PRESET_SLIDER_VALUE } from "@/lib/latency";
import { useT } from "@/lib/preferences";
import type { ParamsSource } from "@/lib/useLiveParams";
import { cn } from "@/lib/utils";
import {
  type LanguageProfile,
  type LanguageProfileKind,
  type LatencyPreset,
  type LiveParams,
  profileSupportsLive,
} from "@/types/core";

const PROFILE_KINDS: LanguageProfileKind[] = ["fr_en_mixed", "french", "english", "other"];

function profileFromKind(kind: LanguageProfileKind): LanguageProfile {
  return kind === "other" ? { kind, lang: null } : { kind };
}

const PRESETS: { preset: LatencyPreset; emoji: string }[] = [
  { preset: "instant", emoji: "⚡" },
  { preset: "balanced", emoji: "⚖️" },
  { preset: "accurate", emoji: "🎯" },
];

export interface LiveControlsProps {
  profile: LanguageProfile;
  onProfileChange(profile: LanguageProfile): void;
  slider: number;
  onSliderChange(value: number): void;
  params: LiveParams;
  paramsSource: ParamsSource;
  disabled?: boolean;
  className?: string;
}

export function LiveControls({
  profile,
  onProfileChange,
  slider,
  onSliderChange,
  params,
  paramsSource,
  disabled,
  className,
}: LiveControlsProps) {
  const t = useT();
  const id = useId();
  const activePreset = PRESETS.find((p) => PRESET_SLIDER_VALUE[p.preset] === slider)?.preset;

  return (
    <Card className={cn("flex flex-col gap-5 p-5", className)}>
      <h2 className="font-serif text-lg font-semibold tracking-tight">{t("controls.title")}</h2>

      <div className="space-y-2">
        <Label htmlFor={`${id}-profile`}>{t("controls.profile")}</Label>
        <Select
          value={profile.kind}
          onValueChange={(k) => onProfileChange(profileFromKind(k as LanguageProfileKind))}
          disabled={disabled}
        >
          <SelectTrigger id={`${id}-profile`}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {PROFILE_KINDS.map((k) => (
              <SelectItem key={k} value={k}>
                {t(`controls.profile.${k}`)}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        {profile.kind === "other" && (
          <Input
            aria-label={t("controls.profile.otherCode")}
            placeholder={t("controls.profile.otherCode")}
            maxLength={2}
            value={profile.lang ?? ""}
            disabled={disabled}
            onChange={(e) => {
              const code = e.target.value.toLowerCase().replace(/[^a-z]/g, "");
              onProfileChange({ kind: "other", lang: code === "" ? null : code });
            }}
          />
        )}
        {!profileSupportsLive(profile) && (
          <p className="flex gap-2 text-xs leading-snug text-muted-foreground">
            <Info className="mt-px size-3.5 shrink-0" />
            {t("controls.profile.noLive")}
          </p>
        )}
      </div>

      <Separator />

      <div className="space-y-3">
        <div className="flex items-baseline justify-between">
          <Label htmlFor={`${id}-latency`}>{t("controls.latency")}</Label>
          <span className="text-xs text-muted-foreground">
            {activePreset ? t(`controls.preset.${activePreset}`) : t("controls.preset.custom")}
          </span>
        </div>
        <Slider
          id={`${id}-latency`}
          aria-label={t("controls.latency")}
          min={0}
          max={1}
          step={0.05}
          value={[slider]}
          onValueChange={([v]) => v !== undefined && onSliderChange(v)}
          disabled={disabled}
        />
        <div className="grid grid-cols-3 text-xs">
          {PRESETS.map(({ preset, emoji }, i) => (
            <button
              key={preset}
              type="button"
              disabled={disabled}
              onClick={() => onSliderChange(PRESET_SLIDER_VALUE[preset])}
              aria-pressed={activePreset === preset}
              className={cn(
                "flex items-center gap-1 rounded-sm py-1 transition-colors outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/40 disabled:pointer-events-none",
                i === 0 && "justify-start",
                i === 1 && "justify-center",
                i === 2 && "justify-end",
                activePreset === preset ? "font-medium text-foreground" : "text-muted-foreground",
              )}
            >
              <span aria-hidden>{emoji}</span>
              {t(`controls.preset.${preset}`)}
            </button>
          ))}
        </div>
      </div>

      <div className="space-y-2">
        <div className="space-y-0.5">
          <p className="text-xs font-medium tracking-wide text-muted-foreground uppercase">
            {t("controls.params")}
          </p>
          <p className="text-[11px] text-muted-foreground">
            {t(paramsSource === "rust" ? "controls.source.rust" : "controls.source.fallback")}
          </p>
        </div>
        <ParamsTable params={params} />
      </div>
    </Card>
  );
}

function ParamsTable({ params }: { params: LiveParams }) {
  const t = useT();
  const fmt = new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 });
  const rows: [string, string][] = [
    [t("params.chunk_ms"), `${params.chunk_ms} ms`],
    [t("params.end_silence_ms"), `${params.end_silence_ms} ms`],
    [t("params.max_utterance_s"), `${fmt.format(params.max_utterance_s)} s`],
    [t("params.show_unstable_tail"), t(params.show_unstable_tail ? "common.yes" : "common.no")],
    [t("params.cleaning"), t(`cleaning.${params.cleaning}`)],
    [t("params.target_ttft_ms"), `≤ ${params.target_ttft_ms} ms`],
    [t("params.target_finalization_ms"), `≤ ${params.target_finalization_ms} ms`],
  ];
  return (
    <dl className="grid grid-cols-[1fr_auto] gap-x-4 gap-y-1.5 rounded-md bg-muted/60 px-3 py-2.5 text-[13px]">
      {rows.map(([k, v]) => (
        <div key={k} className="contents">
          <dt className="whitespace-nowrap text-muted-foreground">{k}</dt>
          <dd className="text-right font-medium tabular-nums">{v}</dd>
        </div>
      ))}
    </dl>
  );
}
