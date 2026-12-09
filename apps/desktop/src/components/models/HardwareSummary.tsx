// « Votre PC »: detected hardware in plain words (« Tester mon PC » result).

import { Cpu, HardDrive, type LucideIcon, MemoryStick, Monitor, TriangleAlert } from "lucide-react";
import { Card } from "@/components/ui/misc";
import { type HardwareLine, describeBudget, describeHardware } from "@/lib/labView";
import { usePreferences, useT } from "@/lib/preferences";
import { cn } from "@/lib/utils";
import type { HardwareInfo, MemoryBudget } from "@/types/models";

const ICONS: Record<HardwareLine["id"], LucideIcon> = {
  gpu: Monitor,
  vram: MemoryStick,
  ram: MemoryStick,
  cpu: Cpu,
  disk: HardDrive,
};

export function HardwareSummary({
  hardware,
  budget,
  warnings,
}: {
  hardware: HardwareInfo | undefined;
  budget: MemoryBudget | undefined;
  /** Machine-level warnings from the calibration. */
  warnings: string[];
}) {
  const t = useT();
  const { locale } = usePreferences();
  const lines = describeHardware(hardware, t, locale);
  const budgetLine = describeBudget(budget, t, locale);
  const notes = Array.isArray(hardware?.notes) ? hardware.notes.filter((n) => typeof n === "string") : [];

  return (
    <Card className="flex flex-col gap-4 p-5">
      <h3 className="font-serif text-base font-semibold tracking-tight">{t("lab.hw.title")}</h3>
      <dl className="grid gap-x-6 gap-y-3 sm:grid-cols-2">
        {lines.map(({ id, label, value, muted }) => {
          const Icon = ICONS[id];
          return (
            <div key={id} className="flex items-start gap-2.5">
              <Icon className="mt-0.5 size-4 shrink-0 text-muted-foreground" strokeWidth={1.75} aria-hidden />
              <div className="min-w-0">
                <dt className="text-xs text-muted-foreground">{label}</dt>
                <dd className={cn("text-sm font-medium break-words", muted && "font-normal text-muted-foreground")}>
                  {value}
                </dd>
              </div>
            </div>
          );
        })}
      </dl>
      {budgetLine && <p className="text-xs leading-relaxed text-muted-foreground">{budgetLine}</p>}
      {warnings.length > 0 && (
        <ul className="space-y-1.5 rounded-md bg-live/10 px-3 py-2 text-sm">
          {warnings.map((w) => (
            <li key={w} className="flex gap-2">
              <TriangleAlert className="mt-0.5 size-4 shrink-0 text-live" aria-hidden />
              <span>{w}</span>
            </li>
          ))}
        </ul>
      )}
      {notes.length > 0 && (
        <ul className="space-y-0.5 text-xs text-muted-foreground">
          {notes.map((n) => (
            <li key={n}>{n}</li>
          ))}
        </ul>
      )}
    </Card>
  );
}
