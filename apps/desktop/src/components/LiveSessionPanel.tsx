// Real dictation controls: shortcut arming, in-app test session, microphone,
// correction mode, engine loading state, local AI cleaning, required models
// and notices (warnings, failures, erase).

import { Check, Circle, Download, Mic, Square, TriangleAlert, X } from "lucide-react";
import { useId } from "react";
import { CleaningState, CorrectionModes, LevelMeter, MicPicker } from "@/components/DictationSettings";
import { Button } from "@/components/ui/button";
import { Badge, Card, Label, Separator } from "@/components/ui/misc";
import { Switch } from "@/components/ui/switch";
import {
  type AudioLevel,
  type CorrectionMode,
  type LiveSessionState,
  type MicChoice,
  type MicrophoneInfo,
  type ModelPresence,
  type Notice,
  sessionActive,
} from "@/lib/liveSession";
import { type TFunction, useT } from "@/lib/preferences";
import { cn } from "@/lib/utils";
import type { JobWarning } from "@/types/core";

export interface ShortcutInfo {
  accelerator: string;
  registered: boolean;
}

export interface LiveSessionPanelProps {
  state: LiveSessionState;
  available: boolean;
  shortcut: ShortcutInfo | null;
  models: ModelPresence[] | null;
  /** Input devices (`null`: not listed yet). */
  microphones?: MicrophoneInfo[] | null;
  /** Microphone level while listening. */
  level?: AudioLevel | null;
  onArm(armed: boolean): void;
  onStart(): void;
  onStop(): void;
  onMicChange?(mic: MicChoice | null): void;
  onRefreshMicrophones?(): void;
  onCorrectionChange?(mode: CorrectionMode): void;
  /** Opens the « Modèles » screen (shown when a required model is missing). */
  onOpenModels?(): void;
  className?: string;
}

export function warningText(t: TFunction, w: JobWarning): string {
  switch (w.kind) {
    case "cleaning_deferred":
      return t("warning.cleaning_deferred", { queue: w.queue_len, threshold: w.threshold });
    case "cleaning_disabled":
      return t("warning.cleaning_disabled", { queue: w.queue_len, threshold: w.threshold });
    case "cleaning_resumed":
      return t("warning.cleaning_resumed");
    case "engine_error":
      return t("warning.engine_error", { pass: w.pass, error: w.error });
    case "unsupported_audio":
      return t("warning.unsupported_audio", { rate: w.sample_rate });
  }
}

export function noticeText(t: TFunction, n: Notice): string {
  switch (n.kind) {
    case "warning":
      return warningText(t, n.warning);
    case "failed":
      return t("notice.failed", { error: n.error });
    case "erase":
      return t("notice.erase");
    case "injection_error":
      return t("notice.injection", { error: n.error });
  }
}

export function LiveSessionPanel({
  state,
  available,
  shortcut,
  models,
  microphones = null,
  level = null,
  onArm,
  onStart,
  onStop,
  onMicChange,
  onRefreshMicrophones,
  onCorrectionChange,
  onOpenModels,
  className,
}: LiveSessionPanelProps) {
  const t = useT();
  const id = useId();
  const { status } = state;

  if (!available) {
    return (
      <Card className={cn("p-6 text-sm leading-relaxed text-muted-foreground", className)}>
        {t("liveSession.unavailable")}
      </Card>
    );
  }

  const active = sessionActive(status);
  const engines = status?.engines ?? { state: "idle" as const };
  const accelerator = shortcut?.accelerator ?? "Ctrl+Maj+Espace";
  const injected = state.lastInjection?.actions.reduce(
    (n, a) => (a.type === "inject" ? n + [...a.value].length : n),
    0,
  );

  return (
    <Card className={cn("flex flex-col gap-5 p-6", className)}>
      <div className="flex items-center justify-between gap-2">
        <h2 className="text-lg font-bold">{t("liveSession.title")}</h2>
        <Badge variant={status?.session.state === "listening" ? "live" : "outline"}>
          {t(`liveSession.session.${status?.session.state ?? "idle"}`)}
        </Badge>
      </div>

      <div className="space-y-2">
        <div className="flex items-center justify-between gap-3">
          <Label htmlFor={`${id}-arm`}>{t("liveSession.arm")}</Label>
          <Switch
            id={`${id}-arm`}
            checked={status?.armed ?? false}
            onCheckedChange={(v) => onArm(v)}
            disabled={status === null}
          />
        </div>
        <p className="text-[13px] leading-snug text-muted-foreground">
          {t("liveSession.armHint", { shortcut: accelerator })}
        </p>
        {shortcut && !shortcut.registered && (
          <p className="flex gap-2 text-xs text-destructive">
            <TriangleAlert className="mt-px size-3.5 shrink-0" />
            {t("liveSession.shortcutTaken", { shortcut: accelerator })}
          </p>
        )}
      </div>

      <div className="flex flex-col gap-1.5">
        {active ? (
          <Button variant="outline" onClick={onStop}>
            <Square className="fill-current" />
            {t("liveSession.stop")}
          </Button>
        ) : (
          <Button onClick={onStart} disabled={status === null}>
            <Mic />
            {t("liveSession.test")}
          </Button>
        )}
        <p className="text-[13px] leading-snug text-muted-foreground">
          {status?.start_pending ? t("liveSession.pending") : t("liveSession.testHint")}
        </p>
        <LevelMeter level={level} />
      </div>

      {onMicChange && (
        <MicPicker
          microphones={microphones}
          value={status?.mic ?? null}
          notice={status?.mic_notice ?? null}
          disabled={status === null}
          onChange={onMicChange}
          onRefresh={onRefreshMicrophones}
        />
      )}

      {onCorrectionChange && (
        <CorrectionModes
          value={status?.correction ?? "clean"}
          onChange={onCorrectionChange}
          disabled={status === null}
        />
      )}

      <Separator />

      <div className="space-y-1.5 text-sm" aria-live="polite">
        {engines.state === "idle" && (
          <p className="text-muted-foreground">{t("liveSession.engines.idle")}</p>
        )}
        {engines.state === "loading" && (
          <p>
            {t("liveSession.engines.loading", {
              step: Math.max(engines.step, 1),
              total: engines.total,
              name: engines.current ?? "…",
            })}
          </p>
        )}
        {engines.state === "ready" && (
          <p className="flex items-center gap-1.5">
            <Check className="size-4 text-cleaned" />
            {t("liveSession.engines.ready")}
          </p>
        )}
        {engines.state === "failed" && (
          <div className="space-y-1 text-destructive">
            <p className="font-bold">{t("liveSession.engines.failed")}</p>
            {engines.error.split("\n").map((line) => (
              <p key={line} className="text-xs leading-snug">
                {line}
              </p>
            ))}
          </div>
        )}
        {status?.last_error && engines.state !== "failed" && (
          <p className="text-xs leading-snug text-destructive">{status.last_error}</p>
        )}
        <CleaningState engines={engines} models={models} correction={status?.correction ?? "clean"} />
        {injected !== undefined && injected > 0 && (
          <p className="text-xs text-muted-foreground">
            {t("liveSession.lastInjection", { count: injected })}
          </p>
        )}
      </div>

      {models && models.length > 0 && (
        <div className="space-y-1.5">
          <Label>{t("liveSession.models")}</Label>
          <ul className="space-y-2 rounded-lg bg-surface px-3.5 py-3 text-[13px]">
            {models.map((m) => (
              <li key={m.model_id} className="flex items-start gap-1.5" title={m.problem ?? m.path}>
                {m.present ? (
                  <Check className="mt-px size-3.5 shrink-0 text-cleaned" />
                ) : m.optional ? (
                  <Circle className="mt-px size-3.5 shrink-0 text-muted-foreground" />
                ) : (
                  <X className="mt-px size-3.5 shrink-0 text-destructive" />
                )}
                <span>
                  <span className="font-semibold">{m.name}</span>{" "}
                  <span className="text-muted-foreground">
                    · {t(`liveSession.role.${m.role}`)}
                    {m.optional && ` (${t("liveSession.model.optional")})`} ·{" "}
                    {m.present ? t("liveSession.model.present") : t("liveSession.model.missing")}
                  </span>
                  {m.gpu !== undefined && (
                    <span className="block text-muted-foreground">
                      {t("liveSession.model.onGpu", { gpu: m.gpu })}
                    </span>
                  )}
                  {m.replaces !== undefined && (
                    <span className="block text-muted-foreground">
                      {m.reason !== undefined
                        ? t("liveSession.model.replacesBecause", { name: m.replaces, reason: m.reason })
                        : t("liveSession.model.replaces", { name: m.replaces })}
                    </span>
                  )}
                </span>
              </li>
            ))}
          </ul>
          {onOpenModels && models.some((m) => !m.present) && (
            <Button variant="outline" size="sm" className="mt-1" onClick={onOpenModels}>
              <Download aria-hidden />
              {t("liveSession.model.download")}
            </Button>
          )}
        </div>
      )}

      {state.notices.length > 0 && (
        <ul className="space-y-1.5 rounded-lg bg-amber-soft px-3.5 py-3 text-[13px]" aria-live="polite">
          {state.notices.map((n) => (
            <li
              key={n.id}
              className={cn(
                "flex gap-1.5 leading-snug",
                n.kind === "erase" ? "text-muted-foreground" : "text-destructive",
              )}
            >
              <TriangleAlert className="mt-px size-3.5 shrink-0" />
              {noticeText(t, n)}
            </li>
          ))}
        </ul>
      )}
    </Card>
  );
}
