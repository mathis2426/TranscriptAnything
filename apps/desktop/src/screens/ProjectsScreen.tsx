// « Projets »: the list of projects and the creation form. A project
// gathers videos, files and web pages digested into one report by themes.

import { FolderKanban, Plus, Sparkles } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Badge, Input, Label } from "@/components/ui/misc";
import { errorMessage } from "@/lib/libraryApi";
import { useT } from "@/lib/preferences";
import { projectsApi } from "@/lib/projectsApi";
import { hrefOfProject } from "@/lib/routes";
import type { ProjectItem } from "@/types/projects";
import { ScreenFrame, ScreenHeader } from "./EmptyState";

/** Projects list, refreshed on every `project://changed`. */
export function useProjects(): ProjectItem[] | null {
  const [items, setItems] = useState<ProjectItem[] | null>(null);
  useEffect(() => {
    let current = true;
    const load = () =>
      projectsApi
        .list()
        .then((l) => current && setItems(l))
        .catch((e) => toast.error(errorMessage(e)));
    load();
    let un: (() => void) | null = null;
    projectsApi
      .onChanged(load)
      .then((u) => (current ? (un = u) : u()))
      .catch(() => undefined);
    return () => {
      current = false;
      un?.();
    };
  }, []);
  return items;
}

export function ProjectsScreen() {
  const t = useT();
  const id = useId();
  const items = useProjects();
  const [title, setTitle] = useState("");
  const [busy, setBusy] = useState(false);

  const create = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!title.trim()) return;
    setBusy(true);
    try {
      const p = await projectsApi.create(title);
      window.location.hash = hrefOfProject(p.id);
    } catch (err) {
      toast.error(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <ScreenFrame width="medium">
      <ScreenHeader
        title={t("projects.title")}
        subtitle={t("projects.subtitle")}
        badge={projectsApi.demo ? <Badge variant="preview">{t("projects.demo")}</Badge> : undefined}
      />
      <form onSubmit={create} className="flex flex-col gap-2 rounded-2xl bg-surface px-5 py-5 sm:flex-row sm:items-end">
        <div className="flex flex-1 flex-col gap-2">
          <Label htmlFor={`${id}-title`}>{t("projects.new")}</Label>
          <Input
            id={`${id}-title`}
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder={t("projects.newPlaceholder")}
            maxLength={200}
          />
        </div>
        <Button type="submit" disabled={busy || !title.trim()}>
          <Plus aria-hidden />
          {t("projects.create")}
        </Button>
      </form>
      {items === null ? null : items.length === 0 ? (
        <div className="flex flex-col items-start gap-2 rounded-2xl border border-dashed px-6 py-8">
          <FolderKanban className="size-6 text-primary" aria-hidden />
          <p className="text-lg font-bold">{t("projects.empty")}</p>
          <p className="text-soft-foreground">{t("projects.emptyHint")}</p>
        </div>
      ) : (
        <ul className="grid gap-3 sm:grid-cols-2">
          {items.map((p) => (
            <li key={p.id}>
              <a
                href={hrefOfProject(p.id)}
                className="flex h-full flex-col gap-2 rounded-2xl border bg-card px-5 py-4 text-foreground no-underline shadow-soft transition-colors outline-none hover:bg-muted/50 focus-visible:ring-[3px] focus-visible:ring-ring/50"
              >
                <span className="text-lg font-bold break-words">{p.title}</span>
                <span className="text-sm text-soft-foreground">
                  {t("projects.sources", { count: p.source_count, ready: p.ready_count })}
                </span>
                {p.has_synthesis && (
                  <Badge variant="cleaned" className="w-fit">
                    <Sparkles aria-hidden />
                    {t("projects.hasSynthesis")}
                  </Badge>
                )}
              </a>
            </li>
          ))}
        </ul>
      )}
    </ScreenFrame>
  );
}
