// A project: the « Synthèse » tab (the course sheet: CourseView), « Par
// source » (the summary of each source) and « Sources » (adding sources,
// their progress). The header holds the model of the project,
// « Régénérer » and « Envoyer vers Notion ».

import { isTauri } from "@tauri-apps/api/core";
import {
  AlertCircle,
  FileDown,
  FileText,
  FolderOpen,
  LibraryBig,
  Link2,
  LoaderCircle,
  MoreHorizontal,
  Pencil,
  RotateCcw,
  Sparkles,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { useCallback, useEffect, useId, useState } from "react";
import { toast } from "sonner";
import { CourseView, LevelLegend } from "@/components/projects/CourseView";
import { ModelPicker } from "@/components/projects/ModelPicker";
import { NotionExportButton } from "@/components/projects/NotionExport";
import { SourceChip } from "@/components/projects/SourceChip";
import { SourceNotesView } from "@/components/projects/SourceNotesView";
import { SummaryReadiness } from "@/components/SummaryReadiness";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Dialog, DialogClose, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Badge, Input, Label } from "@/components/ui/misc";
import { Progress } from "@/components/ui/progress";
import type { MessageKey } from "@/i18n/messages";
import { errorMessage, libraryApi } from "@/lib/libraryApi";
import { usePreferences, useT } from "@/lib/preferences";
import { readingMinutes } from "@/lib/courseView";
import { isBusy, kindKey, splitLinks, statusKey } from "@/lib/projectView";
import { projectsApi } from "@/lib/projectsApi";
import { hrefOf, hrefOfTranscriptAt, projectIdFromHash } from "@/lib/routes";
import { useHash } from "@/lib/useLibrary";
import { cn } from "@/lib/utils";
import type { LibraryItem } from "@/types/library";
import type {
  AddOutcome,
  AddRequest,
  ProjectDetail,
  ProjectPrefs,
  ProjectSource,
  ProjectSynthesis,
  QueueStatus,
} from "@/types/projects";
import { emptyPrefs, idleQueue } from "@/types/projects";
import { BackLink, ScreenFrame } from "./EmptyState";

type Tab = "synthesis" | "notes" | "sources";

export function ProjectScreen() {
  const hash = useHash();
  const id = projectIdFromHash(hash);
  if (id === null) {
    return (
      <ScreenFrame width="medium">
        <BackLink to="projects" className="-ml-2" />
      </ScreenFrame>
    );
  }
  return <ProjectView key={id} id={id} />;
}

function useProject(id: string) {
  const [detail, setDetail] = useState<ProjectDetail | null | undefined>(undefined);
  const [queue, setQueue] = useState<QueueStatus>(idleQueue);
  const reload = useCallback(() => {
    projectsApi
      .get(id)
      .then(setDetail)
      .catch((e) => toast.error(errorMessage(e)));
  }, [id]);
  useEffect(() => {
    let current = true;
    reload();
    projectsApi
      .queue()
      .then((q) => current && setQueue(q))
      .catch(() => undefined);
    const unlisteners: (() => void)[] = [];
    const keep = (p: Promise<() => void>) =>
      p.then((u) => (current ? unlisteners.push(u) : u())).catch(() => undefined);
    keep(projectsApi.onChanged((c) => c.project_id === id && reload()));
    keep(projectsApi.onQueue((q) => current && setQueue(q)));
    return () => {
      current = false;
      unlisteners.forEach((u) => u());
    };
  }, [id, reload]);
  return { detail, queue, reload };
}

function reportAdd(t: ReturnType<typeof useT>, outcome: AddOutcome) {
  if (outcome.added.length > 0) toast.success(t("project.add.added", { count: outcome.added.length }));
  for (const r of outcome.rejected) toast.error(t("project.add.rejected", { input: r.input, reason: r.reason }));
}

function ProjectView({ id }: { id: string }) {
  const t = useT();
  const { detail, queue, reload } = useProject(id);
  const [tab, setTab] = useState<Tab | null>(null);
  const [renaming, setRenaming] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [dragging, setDragging] = useState(false);
  // The user's choices as shown (at once), until the project reloads.
  const [shownPrefs, setShownPrefs] = useState<ProjectPrefs | null>(null);
  useEffect(() => setShownPrefs(null), [detail]);
  const tabsId = useId();

  const add = useCallback(
    async (request: AddRequest) => {
      try {
        reportAdd(t, await projectsApi.add(id, request));
        reload();
      } catch (e) {
        toast.error(errorMessage(e));
      }
    },
    [id, reload, t],
  );

  // Files dropped on the window: Tauri gives their paths.
  useEffect(() => {
    if (!isTauri()) return;
    let un: (() => void) | null = null;
    let disposed = false;
    import("@tauri-apps/api/webview")
      .then(({ getCurrentWebview }) =>
        getCurrentWebview().onDragDropEvent((e) => {
          if (e.payload.type === "enter" || e.payload.type === "over") setDragging(true);
          else setDragging(false);
          if (e.payload.type === "drop" && e.payload.paths.length > 0) void add({ paths: e.payload.paths });
        }),
      )
      .then((u) => (disposed ? u() : (un = u)))
      .catch(() => undefined);
    return () => {
      disposed = true;
      un?.();
    };
  }, [add]);

  if (detail === undefined) {
    return (
      <ScreenFrame width="medium">
        <BackLink to="projects" className="-ml-2" />
        <LoaderCircle className="mx-auto size-6 animate-spin text-muted-foreground" aria-hidden />
      </ScreenFrame>
    );
  }
  if (detail === null) {
    return (
      <ScreenFrame width="medium">
        <BackLink to="projects" className="-ml-2" />
        <p className="text-lg font-bold">{t("projects.notFound")}</p>
      </ScreenFrame>
    );
  }

  const { project, sources, synthesis } = detail;
  const current: Tab = tab ?? (synthesis ? "synthesis" : "sources");
  const ours = queue.project_id === id;
  const writing = ours && queue.step === "synthesis";
  const prefs = shownPrefs ?? detail.prefs ?? emptyPrefs;
  const course = synthesis?.course ?? null;
  const regenerate = () => void projectsApi.regenerate(id).catch((e) => toast.error(errorMessage(e)));
  const exportMarkdown = () =>
    void projectsApi
      .exportMarkdown(id)
      .then((path) => path && toast.success(t("project.export.saved", { path })))
      .catch((e) => toast.error(errorMessage(e)));

  return (
    <ScreenFrame width="medium" className={cn(dragging && "ring-2 ring-primary/40 ring-inset")}>
      <BackLink to="projects" className="-ml-2" />
      <header className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 space-y-1">
          <h1 className="text-[28px] leading-tight font-bold break-words">{project.title}</h1>
          <p className="flex flex-wrap items-center gap-x-1.5 gap-y-1 text-sm text-muted-foreground">
            <span>
              {course
                ? t("project.course.meta", { count: project.source_count, minutes: readingMinutes(course) })
                : t("projects.sources", { count: project.source_count, ready: project.ready_count })}
            </span>
            <span aria-hidden>·</span>
            <ModelPicker projectId={id} revision={detail} />
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {synthesis && (
            <>
              <Button variant="outline" size="sm" onClick={regenerate} disabled={writing}>
                {writing ? <LoaderCircle className="animate-spin" aria-hidden /> : <RotateCcw aria-hidden />}
                {t("project.synthesis.regenerate")}
              </Button>
              <NotionExportButton projectId={id} disabled={writing} primary />
            </>
          )}
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="ghost" size="icon" aria-label={t("projects.rename")}>
                <MoreHorizontal aria-hidden />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              {course && (
                <DropdownMenuItem onSelect={exportMarkdown}>
                  <FileDown aria-hidden />
                  {t("project.export.markdown")}
                </DropdownMenuItem>
              )}
              <DropdownMenuItem onSelect={() => setRenaming(true)}>
              <Pencil aria-hidden />
              {t("projects.rename")}
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => setDeleting(true)} className="text-recording">
              <Trash2 aria-hidden />
              {t("projects.delete")}
            </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
      </header>

      {queue.waiting_for_model && !projectsApi.demo && <SummaryReadiness missingHint={queue.missing} />}
      {ours && queue.step && <QueueBanner queue={queue} sources={sources} />}
      {dragging && (
        <p className="rounded-lg bg-primary-soft px-4 py-3 font-semibold text-primary">{t("project.add.drop")}</p>
      )}

      <div role="tablist" aria-label={project.title} className="flex w-fit gap-1 rounded-full bg-muted p-1">
        {(["synthesis", "notes", "sources"] as const).map((k) => (
          <button
            key={k}
            id={`${tabsId}-tab-${k}`}
            type="button"
            role="tab"
            aria-selected={current === k}
            aria-controls={`${tabsId}-panel`}
            onClick={() => setTab(k)}
            className={cn(
              "min-h-10 rounded-full px-5 text-[15px] font-semibold transition-colors outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50",
              current === k ? "bg-card text-foreground shadow-soft" : "text-soft-foreground hover:text-foreground",
            )}
          >
            {k === "sources"
              ? t("project.tab.sourcesCount", { count: sources.length })
              : t(`project.tab.${k}` as MessageKey)}
          </button>
        ))}
      </div>
      <div id={`${tabsId}-panel`} role="tabpanel" aria-labelledby={`${tabsId}-tab-${current}`} className="flex flex-col gap-8">
        {current === "sources" ? (
          <>
            <AddSources onAdd={add} />
            <SourceList sources={sources} queue={ours ? queue : null} reload={reload} />
          </>
        ) : current === "notes" ? (
          <SourceNotesView projectId={id} sources={sources} revision={detail} />
        ) : (
          <SynthesisView
            projectId={id}
            synthesis={synthesis}
            sources={sources}
            stale={detail.stale}
            writing={writing}
            prefs={prefs}
            onPrefs={setShownPrefs}
          />
        )}
      </div>

      <RenameProject
        open={renaming}
        title={project.title}
        onOpenChange={setRenaming}
        onSave={async (title) => {
          await projectsApi.rename(id, title);
          reload();
        }}
      />
      <AlertDialog open={deleting} onOpenChange={setDeleting}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("projects.deleteTitle", { title: project.title })}</AlertDialogTitle>
            <AlertDialogDescription>{t("projects.deleteBody")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("projects.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              onClick={() =>
                void projectsApi
                  .remove(id)
                  .then(() => (window.location.hash = hrefOf("projects")))
                  .catch((e) => toast.error(errorMessage(e)))
              }
            >
              {t("projects.delete")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </ScreenFrame>
  );
}

function QueueBanner({ queue, sources }: { queue: QueueStatus; sources: ProjectSource[] }) {
  const t = useT();
  const source = sources.find((s) => s.id === queue.source_id);
  const step = t(`project.step.${queue.step ?? "summarizing"}` as MessageKey);
  const label = queue.detail ? `${step} ${queue.detail}` : step;
  return (
    <section aria-live="polite" className="flex flex-col gap-3 rounded-2xl bg-surface px-5 py-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <p className="flex min-w-0 items-center gap-2 font-semibold">
          <LoaderCircle className="size-4 shrink-0 animate-spin text-primary" aria-hidden />
          <span className="truncate">{source ? `${label} — ${source.title}` : label}</span>
        </p>
        <Button variant="outline" size="sm" onClick={() => void projectsApi.cancel()}>
          {t("project.queue.cancel")}
        </Button>
      </div>
      {queue.fraction !== null && <Progress value={Math.round(queue.fraction * 100)} aria-label={label} />}
    </section>
  );
}

function AddSources({ onAdd }: { onAdd(request: AddRequest): Promise<void> }) {
  const t = useT();
  const id = useId();
  const [text, setText] = useState("");
  const [picking, setPicking] = useState(false);
  const count = splitLinks(text).length;

  return (
    <section className="flex flex-col gap-4 rounded-2xl bg-surface px-5 py-5">
      <h2 className="text-lg font-bold">{t("project.add.title")}</h2>
      <form
        className="flex flex-col gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          if (count === 0) return;
          void onAdd({ text }).then(() => setText(""));
        }}
      >
        <Label htmlFor={`${id}-links`}>{t("project.add.links")}</Label>
        <textarea
          id={`${id}-links`}
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder={t("project.add.linksPlaceholder")}
          rows={3}
          className="min-h-20 w-full rounded-md border border-input bg-card px-3 py-2 text-[15px] outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
        />
        <Button type="submit" disabled={count === 0} className="w-fit">
          <Link2 aria-hidden />
          {t("project.add.submit")}
          {count > 1 && <Badge variant="secondary">{count}</Badge>}
        </Button>
      </form>
      <div className="flex flex-wrap gap-2">
        <Button
          variant="secondary"
          onClick={() =>
            void projectsApi
              .pickFiles()
              .then((paths) => (paths.length > 0 ? onAdd({ paths }) : undefined))
              .catch((e) => toast.error(errorMessage(e)))
          }
        >
          <Upload aria-hidden />
          {t("project.add.files")}
        </Button>
        <Button variant="secondary" onClick={() => setPicking(true)}>
          <LibraryBig aria-hidden />
          {t("project.add.library")}
        </Button>
      </div>
      <p className="text-sm text-muted-foreground">{t("project.add.filesHint")}</p>
      <LibraryPicker open={picking} onOpenChange={setPicking} onPick={(ids) => onAdd({ transcripts: ids })} />
    </section>
  );
}

function LibraryPicker({
  open,
  onOpenChange,
  onPick,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
  onPick(ids: string[]): Promise<void>;
}) {
  const t = useT();
  const [items, setItems] = useState<LibraryItem[] | null>(null);
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  useEffect(() => {
    if (!open) return;
    setChosen(new Set());
    libraryApi
      .list({ limit: 200 })
      .then((p) => setItems(p.items))
      .catch((e) => toast.error(errorMessage(e)));
  }, [open]);
  const toggle = (id: string) =>
    setChosen((c) => {
      const next = new Set(c);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent aria-describedby={undefined}>
        <DialogHeader>
          <DialogTitle>{t("project.add.libraryTitle")}</DialogTitle>
        </DialogHeader>
        {items?.length === 0 && <p className="text-soft-foreground">{t("project.add.libraryEmpty")}</p>}
        <ul className="flex max-h-80 flex-col gap-1 overflow-y-auto">
          {items?.map((item) => (
            <li key={item.id}>
              <label className="flex min-h-11 cursor-pointer items-center gap-3 rounded-md px-2 hover:bg-muted">
                <input
                  type="checkbox"
                  checked={chosen.has(item.id)}
                  onChange={() => toggle(item.id)}
                  className="size-4 accent-primary"
                />
                <span className="min-w-0 flex-1 truncate">{item.title}</span>
              </label>
            </li>
          ))}
        </ul>
        <DialogFooter>
          <DialogClose asChild>
            <Button type="button" variant="outline">
              {t("projects.cancel")}
            </Button>
          </DialogClose>
          <Button
            disabled={chosen.size === 0}
            onClick={() => void onPick([...chosen]).then(() => onOpenChange(false))}
          >
            {t("project.add.libraryAdd", { count: chosen.size })}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

const STATUS_TONE: Record<string, "secondary" | "live" | "cleaned" | "recording"> = {
  queued: "secondary",
  transcribing: "live",
  summarizing: "live",
  ready: "cleaned",
  error: "recording",
};

function SourceList({
  sources,
  queue,
  reload,
}: {
  sources: ProjectSource[];
  queue: QueueStatus | null;
  reload(): void;
}) {
  const t = useT();
  if (sources.length === 0) {
    return <p className="rounded-2xl border border-dashed px-6 py-8 text-soft-foreground">{t("project.sources.empty")}</p>;
  }
  const act = (p: Promise<unknown>) =>
    void p.then(reload).catch((e) => toast.error(errorMessage(e)));
  return (
    <ul className="flex flex-col gap-2">
      {sources.map((s) => {
        const running = queue?.source_id === s.id;
        return (
          <li key={s.id} className="flex flex-col gap-2 rounded-xl border bg-card px-4 py-3">
            <div className="flex flex-wrap items-center gap-3">
              <SourceIcon source={s} />
              <div className="min-w-0 flex-1">
                <p className="truncate font-semibold">{s.title}</p>
                <p className="text-sm text-muted-foreground">{t(kindKey(s.input))}</p>
              </div>
              <Badge variant={STATUS_TONE[s.status]}>
                {isBusy(s.status) && s.status !== "queued" && <LoaderCircle className="animate-spin" aria-hidden />}
                {t(statusKey(s.status))}
              </Badge>
              {s.transcript_id && (
                <Button variant="ghost" size="sm" asChild>
                  <a href={hrefOfTranscriptAt(s.transcript_id, { tab: "summary" })}>{t("project.source.open")}</a>
                </Button>
              )}
              {s.status === "error" && (
                <Button variant="outline" size="sm" onClick={() => act(projectsApi.retrySource(s.id))}>
                  <RotateCcw aria-hidden />
                  {t("project.source.retry")}
                </Button>
              )}
              <Button
                variant="ghost"
                size="icon"
                aria-label={`${t("project.source.remove")} — ${s.title}`}
                onClick={() => act(projectsApi.removeSource(s.id))}
              >
                <X aria-hidden />
              </Button>
            </div>
            {running && queue?.fraction !== null && queue?.fraction !== undefined && (
              <Progress value={Math.round(queue.fraction * 100)} aria-label={s.title} />
            )}
            {s.error && (
              <p className="flex items-start gap-2 text-sm text-recording">
                <AlertCircle className="mt-0.5 size-4 shrink-0" aria-hidden />
                {s.error}
              </p>
            )}
          </li>
        );
      })}
    </ul>
  );
}

function SourceIcon({ source }: { source: ProjectSource }) {
  const Icon =
    source.input.kind === "document"
      ? FileText
      : source.input.kind === "web"
        ? Link2
        : source.input.kind === "transcript"
          ? LibraryBig
          : FolderOpen;
  return (
    <span className="flex size-10 shrink-0 items-center justify-center rounded-full bg-muted text-primary">
      <Icon className="size-[18px]" aria-hidden />
    </span>
  );
}

function SynthesisView({
  projectId,
  synthesis,
  sources,
  stale,
  writing,
  prefs,
  onPrefs,
}: {
  projectId: string;
  synthesis: ProjectSynthesis | null;
  sources: ProjectSource[];
  stale: boolean;
  writing: boolean;
  prefs: ProjectPrefs;
  onPrefs(prefs: ProjectPrefs): void;
}) {
  const t = useT();
  const { locale } = usePreferences();
  const pending = sources.some((s) => isBusy(s.status));

  if (!synthesis) {
    return (
      <div className="flex flex-col items-start gap-3 rounded-2xl bg-surface px-6 py-7">
        <Sparkles className="size-5 text-primary" aria-hidden />
        <p className="text-[15px] text-soft-foreground">
          {writing ? t("project.synthesis.writing") : t("project.synthesis.empty")}
        </p>
      </div>
    );
  }
  const date = new Date(synthesis.generated_at);
  const course = synthesis.course;
  return (
    <article className="flex flex-col gap-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        {course ? <LevelLegend /> : <span />}
        <p className="text-xs text-muted-foreground">
          {t("project.synthesis.generated", {
            date: Number.isNaN(date.getTime()) ? "—" : date.toLocaleString(locale),
            count: synthesis.source_ids.length,
          })}
        </p>
      </div>
      {(pending || stale || synthesis.fallback || !course) && (
        <p role="note" className="rounded-lg bg-amber-soft px-4 py-3 text-[15px]">
          {pending
            ? t("project.synthesis.pending")
            : stale
              ? t("project.synthesis.stale")
              : !course
                ? t("project.course.legacy")
                : t("project.synthesis.fallback")}
        </p>
      )}
      {course ? (
        <CourseView projectId={projectId} course={course} prefs={prefs} sources={sources} onPrefs={onPrefs} />
      ) : (
        <LegacySynthesis synthesis={synthesis} sources={sources} />
      )}
    </article>
  );
}

/** A synthesis written before the course sheet: themes and outline. */
function LegacySynthesis({ synthesis, sources }: { synthesis: ProjectSynthesis; sources: ProjectSource[] }) {
  const t = useT();
  return (
    <>
      {synthesis.overview && (
        <section className="flex flex-col gap-2">
          <h2 className="text-xl font-bold">{t("project.synthesis.overview")}</h2>
          <p className="text-[15px] leading-relaxed">{synthesis.overview}</p>
        </section>
      )}
      <section className="flex flex-col gap-5">
        <h2 className="text-xl font-bold">{t("project.synthesis.themes")}</h2>
        {synthesis.themes.map((theme, i) => (
          <div key={i} className="flex flex-col gap-3 rounded-2xl border bg-card px-5 py-4">
            <h3 className="text-lg font-bold">{theme.title}</h3>
            {theme.summary && <p className="text-soft-foreground">{theme.summary}</p>}
            <ul className="flex flex-col gap-3">
              {theme.points.map((p, j) => (
                <li key={j} className="flex flex-col gap-1.5">
                  <p className="leading-relaxed">• {p.text}</p>
                  <div className="flex flex-wrap gap-1.5 pl-3">
                    {p.refs.map((r, k) => (
                      <SourceChip key={k} sref={r} sources={sources} />
                    ))}
                  </div>
                </li>
              ))}
            </ul>
          </div>
        ))}
      </section>
      {synthesis.outline.length > 0 && (
        <section className="flex flex-col gap-3">
          <h2 className="text-xl font-bold">{t("project.synthesis.outline")}</h2>
          <ol className="flex list-decimal flex-col gap-2 pl-6">
            {synthesis.outline.map((o, i) => (
              <li key={i}>
                <p className="font-semibold">{o.title}</p>
                {o.points.length > 0 && (
                  <ul className="list-disc pl-5 text-soft-foreground">
                    {o.points.map((p, j) => (
                      <li key={j}>{p}</li>
                    ))}
                  </ul>
                )}
              </li>
            ))}
          </ol>
        </section>
      )}
    </>
  );
}

function RenameProject({
  open,
  title,
  onOpenChange,
  onSave,
}: {
  open: boolean;
  title: string;
  onOpenChange(open: boolean): void;
  onSave(title: string): Promise<void>;
}) {
  const t = useT();
  const id = useId();
  const [value, setValue] = useState(title);
  useEffect(() => {
    if (open) setValue(title);
  }, [open, title]);
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent aria-describedby={undefined}>
        <form
          className="flex flex-col gap-5"
          onSubmit={(e) => {
            e.preventDefault();
            if (!value.trim()) return;
            void onSave(value)
              .then(() => onOpenChange(false))
              .catch((err) => toast.error(errorMessage(err)));
          }}
        >
          <DialogHeader>
            <DialogTitle>{t("projects.rename")}</DialogTitle>
          </DialogHeader>
          <div className="flex flex-col gap-2">
            <Label htmlFor={`${id}-t`}>{t("projects.new")}</Label>
            <Input id={`${id}-t`} value={value} onChange={(e) => setValue(e.target.value)} maxLength={200} autoFocus />
          </div>
          <DialogFooter>
            <DialogClose asChild>
              <Button type="button" variant="outline">
                {t("projects.cancel")}
              </Button>
            </DialogClose>
            <Button type="submit" disabled={!value.trim()}>
              {t("projects.save")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
