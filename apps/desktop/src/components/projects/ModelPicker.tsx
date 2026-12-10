// Model of a project's local AI: « Rapide (2B) / Équilibré (4B) /
// Qualité (9B) ». Only installed models can be chosen; the others offer
// « Télécharger ». Each shows where it runs and a rough duration.

import { ChevronDown, Download, LoaderCircle } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { toast } from "sonner";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { errorMessage } from "@/lib/libraryApi";
import { downloadStore } from "@/lib/modelsApi";
import { useT } from "@/lib/preferences";
import { projectsApi } from "@/lib/projectsApi";
import { cn } from "@/lib/utils";
import type { ModelChoice } from "@/types/projects";

/** `Équilibré (4B)` from the tier label and the model name. */
export function tierName(choice: Pick<ModelChoice, "label" | "name">): string {
  const size = /(\d+(?:\.\d+)?B)\b/i.exec(choice.name)?.[1];
  return size ? `${choice.label} (${size.toUpperCase()})` : choice.label;
}

export function ModelPicker({ projectId, revision }: { projectId: string; revision: unknown }) {
  const t = useT();
  const [choices, setChoices] = useState<ModelChoice[] | null>(null);
  const [downloading, setDownloading] = useState<string | null>(null);
  const load = useCallback(() => {
    projectsApi
      .models(projectId)
      .then(setChoices)
      .catch(() => setChoices([]));
  }, [projectId]);
  useEffect(load, [load, revision]);

  const selected = choices?.find((c) => c.selected);
  const name = selected ? tierName(selected) : t("project.model.auto");
  return (
    <DropdownMenu onOpenChange={(open) => open && load()}>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          className="inline-flex items-center gap-1.5 rounded-full border bg-card px-2.5 py-0.5 text-xs font-semibold text-foreground outline-none hover:bg-muted focus-visible:ring-[3px] focus-visible:ring-ring/50"
        >
          {t("project.model.label", { name })}
          <ChevronDown className="size-3.5" aria-hidden />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-80">
        <DropdownMenuLabel>{t("project.model.title")}</DropdownMenuLabel>
        <DropdownMenuSeparator />
        {(choices ?? []).map((c) =>
          c.installed ? (
            <DropdownMenuItem
              key={c.tier}
              onSelect={() =>
                void projectsApi
                  .setModel(projectId, c.tier)
                  .then(() => {
                    load();
                    if (!c.selected) toast.success(t("project.model.saved"));
                  })
                  .catch((e) => toast.error(errorMessage(e)))
              }
              className={cn("flex flex-col items-start gap-0", c.selected && "bg-primary-soft")}
            >
              <span className="font-semibold">
                {c.selected ? "✓ " : ""}
                {tierName(c)}
              </span>
              <span className="text-xs text-muted-foreground">
                {[c.minutes !== null ? t("project.model.minutes", { minutes: c.minutes }) : null, c.placement]
                  .filter(Boolean)
                  .join(" · ")}
              </span>
            </DropdownMenuItem>
          ) : (
            <DropdownMenuItem
              key={c.tier}
              onSelect={(e) => {
                e.preventDefault();
                if (downloading) return;
                setDownloading(c.model_id);
                downloadStore.start(c.model_id, () => {
                  setDownloading(null);
                  load();
                });
              }}
              className="flex items-center justify-between gap-3"
            >
              <span className="text-muted-foreground">{tierName(c)}</span>
              <span className="inline-flex items-center gap-1 text-xs font-semibold text-primary">
                {downloading === c.model_id ? (
                  <LoaderCircle className="size-3.5 animate-spin" aria-hidden />
                ) : (
                  <Download className="size-3.5" aria-hidden />
                )}
                {downloading === c.model_id ? t("project.model.downloading") : t("project.model.download")}
              </span>
            </DropdownMenuItem>
          ),
        )}
        <DropdownMenuSeparator />
        <p className="px-2 py-1.5 text-xs text-muted-foreground">{t("project.model.hint")}</p>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
