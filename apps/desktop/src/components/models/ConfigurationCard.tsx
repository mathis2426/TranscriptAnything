// One proposed configuration (Léger / Équilibré / Qualité) as a card.

import { ArrowDownRight, Check, CircleCheck, Download, Star, TriangleAlert } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Badge, Card } from "@/components/ui/misc";
import { type ConfigurationView, formatBytes } from "@/lib/labView";
import { usePreferences, useT } from "@/lib/preferences";
import { cn } from "@/lib/utils";

export interface ConfigurationCardProps {
  view: ConfigurationView;
  /** The tier to highlight. */
  highlighted: boolean;
  /** This configuration is the saved choice. */
  chosen: boolean;
  choosing: boolean;
  /** Bytes still to download for its models (`null` = unknown yet). */
  toDownload: number | null;
  onChoose(): void;
}

function Stars({ value, label }: { value: number; label: string }) {
  return (
    <span className="inline-flex items-center gap-0.5" role="img" aria-label={label}>
      {[1, 2, 3, 4, 5].map((i) => (
        <Star
          key={i}
          aria-hidden
          className={cn("size-3.5", i <= value ? "fill-live text-live" : "text-muted-foreground/40")}
        />
      ))}
    </span>
  );
}

export function ConfigurationCard({ view, highlighted, chosen, choosing, toDownload, onChoose }: ConfigurationCardProps) {
  const t = useT();
  const { locale } = usePreferences();
  const v = view;

  return (
    <Card
      aria-label={v.label}
      className={cn(
        "flex flex-col gap-4 p-5",
        highlighted && v.available && "ring-2 ring-primary/50",
        chosen && "ring-2 ring-cleaned",
        !v.available && "bg-muted/40 shadow-none",
      )}
    >
      <header className="space-y-1">
        <div className="flex flex-wrap items-center gap-2">
          <h3 className={cn("font-serif text-lg font-semibold tracking-tight", !v.available && "text-muted-foreground")}>
            {v.label}
          </h3>
          {v.recommended && v.available && <Badge>{t("lab.recommended")}</Badge>}
          {chosen && (
            <Badge variant="cleaned">
              <Check aria-hidden />
              {t("lab.chosen")}
            </Badge>
          )}
          {!v.available && <Badge variant="outline">{t("lab.unavailable")}</Badge>}
        </div>
        {v.hint && <p className="text-xs text-muted-foreground">{v.hint}</p>}
      </header>

      {!v.available ? (
        <div className="space-y-1.5 text-sm text-muted-foreground">
          <p>{v.unavailableReason}</p>
          {v.sameAs && <p className="text-xs">{t("lab.sameAs", { tier: v.sameAs })}</p>}
        </div>
      ) : (
        <>
          <dl className="grid grid-cols-[auto_1fr] items-center gap-x-3 gap-y-1.5 text-sm">
            {v.quality !== null && (
              <>
                <dt className="text-muted-foreground">{t("lab.quality")}</dt>
                <dd className="flex items-center gap-2">
                  <Stars value={v.quality} label={t("lab.qualityValue", { label: v.qualityLabel ?? "", score: v.quality })} />
                  <span>{v.qualityLabel}</span>
                </dd>
              </>
            )}
            {v.liveSpeed !== null && (
              <>
                <dt className="text-muted-foreground">{t("lab.liveSpeed")}</dt>
                <dd>{v.liveSpeed}</dd>
              </>
            )}
            {v.summarySpeed !== null && (
              <>
                <dt className="text-muted-foreground">{t("lab.summarySpeed")}</dt>
                <dd>{v.summarySpeed}</dd>
              </>
            )}
          </dl>

          <ul className="space-y-2 border-t pt-3">
            {v.models.map((m) => (
              <li key={`${m.role}-${m.modelId}`} className="text-sm leading-snug">
                <p className="text-xs text-muted-foreground">{m.roleLabel}</p>
                <p className="font-medium">{m.name}</p>
                {m.placement && (
                  <p className={cn("text-xs text-muted-foreground", m.placementWarning && "text-destructive")}>
                    {m.placement}
                  </p>
                )}
              </li>
            ))}
          </ul>

          {v.downgrades.length > 0 && (
            <div className="space-y-1">
              <p className="text-xs font-medium text-muted-foreground">{t("lab.downgrades")}</p>
              <ul className="space-y-1 text-xs text-muted-foreground">
                {v.downgrades.map((d) => (
                  <li key={d} className="flex gap-1.5">
                    <ArrowDownRight className="mt-px size-3.5 shrink-0" aria-hidden />
                    <span>{d}</span>
                  </li>
                ))}
              </ul>
            </div>
          )}
          {v.warnings.length > 0 && (
            <div className="space-y-1">
              <p className="text-xs font-medium text-muted-foreground">{t("lab.warnings")}</p>
              <ul className="space-y-1 text-xs">
                {v.warnings.map((w) => (
                  <li key={w} className="flex gap-1.5">
                    <TriangleAlert className="mt-px size-3.5 shrink-0 text-live" aria-hidden />
                    <span>{w}</span>
                  </li>
                ))}
              </ul>
            </div>
          )}

          <div className="mt-auto space-y-2 pt-1">
            {toDownload !== null && (
              <p className="flex items-center gap-1.5 text-xs text-muted-foreground">
                {toDownload > 0 ? (
                  <>
                    <Download className="size-3.5" aria-hidden />
                    {t("lab.toDownload", { size: formatBytes(toDownload, locale) })}
                  </>
                ) : (
                  <>
                    <CircleCheck className="size-3.5 text-cleaned" aria-hidden />
                    {t("lab.allDownloaded")}
                  </>
                )}
              </p>
            )}
            <Button
              className="w-full"
              variant={chosen ? "secondary" : highlighted ? "default" : "outline"}
              disabled={chosen || choosing}
              onClick={onChoose}
            >
              {chosen ? (
                <>
                  <Check aria-hidden />
                  {t("lab.chosenButton")}
                </>
              ) : (
                t("lab.choose")
              )}
            </Button>
          </div>
        </>
      )}
    </Card>
  );
}
