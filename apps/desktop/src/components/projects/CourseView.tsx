// The course sheet of a project (« Synthèse » tab): « En 30 secondes »,
// the concept map, the chapters by level (« Essentiel » / « Important » /
// « Bon à savoir », changed with one click on the badge), what the sources
// say together, the checklist (ticks kept per project) and the sources.
// Citations only appear as chips at the end of each chapter.

import { LoaderCircle } from "lucide-react";
import { Fragment, useEffect, useState } from "react";
import { toast } from "sonner";
import { Card } from "@/components/ui/misc";
import type { MessageKey } from "@/i18n/messages";
import {
  chips,
  durationLabel,
  figureOf,
  nextLevel,
  orderedChapters,
  saidBy,
  spans,
} from "@/lib/courseView";
import { errorMessage } from "@/lib/libraryApi";
import { useT } from "@/lib/preferences";
import { anchorLabel } from "@/lib/projectView";
import { projectsApi } from "@/lib/projectsApi";
import { cn } from "@/lib/utils";
import type { Chapter, Course, Figure, Level, ProjectPrefs, ProjectSource } from "@/types/projects";
import { ConceptMap } from "./ConceptMap";
import { SourceChip } from "./SourceChip";

type T = ReturnType<typeof useT>;

/** `**bold**` of the generated text. */
export function Rich({ text }: { text: string }) {
  return (
    <>
      {spans(text).map((s, i) => (s.bold ? <b key={i}>{s.text}</b> : <Fragment key={i}>{s.text}</Fragment>))}
    </>
  );
}

const DOT: Record<Level, string> = {
  essential: "bg-amber",
  important: "bg-primary",
  bonus: "bg-input",
};

const BADGE: Record<Level, string> = {
  essential: "bg-amber-soft text-amber",
  important: "bg-primary-soft text-primary",
  bonus: "bg-muted text-muted-foreground",
};

export function levelLabel(t: T, level: Level): string {
  return t(`project.course.level.${level}` as MessageKey);
}

export function LevelLegend() {
  const t = useT();
  return (
    <ul aria-label={t("project.course.legend")} className="flex flex-wrap gap-4 text-xs text-muted-foreground">
      {(["essential", "important", "bonus"] as const).map((l) => (
        <li key={l} className="inline-flex items-center gap-1.5">
          <span className={cn("size-[9px] rounded-full", DOT[l])} aria-hidden />
          {levelLabel(t, l)}
        </li>
      ))}
    </ul>
  );
}

export interface CourseViewProps {
  projectId: string;
  course: Course;
  prefs: ProjectPrefs;
  sources: readonly ProjectSource[];
  /** The user's choices changed (returned by the app). */
  onPrefs(prefs: ProjectPrefs): void;
}

export function CourseView({ projectId, course, prefs, sources, onPrefs }: CourseViewProps) {
  const t = useT();
  const save = (p: Promise<ProjectPrefs>) => void p.then(onPrefs).catch((e) => toast.error(errorMessage(e)));
  const ordered = orderedChapters(course, prefs);
  return (
    <div className="flex flex-col gap-5">
      {course.tldr.length > 0 && (
        <section className="rounded-[18px] bg-primary px-6 py-5 text-primary-foreground dark:border dark:border-primary/30 dark:bg-primary-soft dark:text-foreground">
          <h2 className="text-xs font-extrabold tracking-[0.08em] uppercase opacity-80">{t("project.course.tldr")}</h2>
          <ol className="mt-2 flex list-decimal flex-col gap-1 pl-5 text-[17px] leading-relaxed">
            {course.tldr.map((s, i) => (
              <li key={i}>
                <Rich text={s} />
              </li>
            ))}
          </ol>
        </section>
      )}

      {course.map.notions.length > 0 && (
        <Card className="px-6 py-5">
          <h2 className="mb-2 text-xl font-bold">{t("project.course.map")}</h2>
          <ConceptMap map={course.map} label={t("project.course.map")} />
        </Card>
      )}

      {ordered.map(({ chapter, level }, i) => (
        <ChapterCard
          key={chapter.id}
          projectId={projectId}
          number={i + 1}
          chapter={chapter}
          level={level}
          figure={figureOf(chapter, prefs)}
          sources={sources}
          onLevel={() => {
            const next = nextLevel(chapter, prefs);
            // Shown at once; the app confirms.
            onPrefs({ ...prefs, levels: withLevel(prefs.levels, chapter.id, next.stored) });
            save(projectsApi.setLevel(projectId, chapter.id, next.stored));
          }}
          onPrefs={onPrefs}
        />
      ))}

      {course.together && (
        <Card className="px-6 py-5">
          <h2 className="text-xl font-bold">{t("project.course.together")}</h2>
          <p className="mt-2 text-[15px] leading-relaxed">
            <Rich text={course.together} />
          </p>
        </Card>
      )}

      {course.checklist.length > 0 && (
        <Card className="px-6 py-5">
          <h2 className="text-xl font-bold">{t("project.course.checklist")}</h2>
          <ul className="mt-2 flex flex-col gap-1">
            {course.checklist.map((item) => {
              const checked = prefs.checked.includes(item.id);
              return (
                <li key={item.id}>
                  <label className="flex min-h-9 cursor-pointer items-baseline gap-3 rounded-md px-1 hover:bg-muted/60">
                    <input
                      type="checkbox"
                      checked={checked}
                      onChange={(e) => {
                        const on = e.target.checked;
                        onPrefs({
                          ...prefs,
                          checked: on ? [...prefs.checked, item.id] : prefs.checked.filter((c) => c !== item.id),
                        });
                        save(projectsApi.setChecked(projectId, item.id, on));
                      }}
                      className="size-4 shrink-0 translate-y-0.5 accent-primary"
                    />
                    <span className={cn(checked && "text-muted-foreground line-through")}>
                      {item.essential && (
                        <span className="mr-1 font-black text-amber" aria-label={levelLabel(t, "essential")}>
                          ★
                        </span>
                      )}
                      <Rich text={item.text} />
                    </span>
                  </label>
                </li>
              );
            })}
          </ul>
        </Card>
      )}

      {course.sources.length > 0 && (
        <Card className="px-6 py-5">
          <h2 className="text-xl font-bold">{t("project.course.sources")}</h2>
          <ul className="mt-2 flex flex-col gap-1 text-sm">
            {course.sources.map((s) => {
              const minutes = durationLabel(s.duration_s);
              return (
                <li key={s.source_id}>
                  <b>{s.title}</b>
                  {s.gist && ` — ${s.gist}`}
                  {minutes && <span className="text-muted-foreground"> {minutes}.</span>}
                </li>
              );
            })}
          </ul>
        </Card>
      )}
    </div>
  );
}

function withLevel(levels: Record<string, Level>, id: string, level: Level | null): Record<string, Level> {
  const next = { ...levels };
  if (level) next[id] = level;
  else delete next[id];
  return next;
}

export function ChapterCard({
  projectId,
  number,
  chapter,
  level,
  figure,
  sources,
  onLevel,
  onPrefs,
}: {
  projectId: string;
  number: number;
  chapter: Chapter;
  level: Level;
  figure: Figure | null;
  sources: readonly ProjectSource[];
  onLevel(): void;
  onPrefs(prefs: ProjectPrefs): void;
}) {
  const t = useT();
  const minor = level === "bonus";
  const said = saidBy(chapter, sources);
  const chipList = chips(chapter.refs, sources);
  const hasMoments = chapter.moments.some((m) => m.anchor?.kind === "time");
  const label = levelLabel(t, level);
  return (
    <Card className={cn("px-6 py-5", minor && "opacity-95")} aria-labelledby={`ch-${chapter.id}`}>
      <h2 id={`ch-${chapter.id}`} className={cn("flex flex-wrap items-center gap-2.5 font-bold", minor ? "text-[17px]" : "text-xl")}>
        <span className="grid size-7 shrink-0 place-items-center rounded-full bg-primary-soft text-sm text-primary">
          {number}
        </span>
        <span className="min-w-0">{chapter.title}</span>
        <button
          type="button"
          onClick={onLevel}
          title={t("project.course.levelChange", { level: label })}
          aria-label={t("project.course.levelChange", { level: label })}
          className={cn(
            "rounded-md px-2 py-0.5 text-[11px] font-extrabold tracking-[0.06em] uppercase transition-opacity outline-none hover:opacity-80 focus-visible:ring-[3px] focus-visible:ring-ring/50",
            BADGE[level],
          )}
        >
          {level === "essential" ? `★ ${label}` : label}
        </button>
      </h2>

      {minor ? (
        <p className="mt-2 text-sm leading-relaxed text-soft-foreground">
          <Rich text={chapter.principle} />
        </p>
      ) : (
        <>
          {chapter.takeaway && (
            <div
              className={cn(
                "my-3 rounded-r-xl border-l-[5px] px-4 py-3 text-[17px] font-bold",
                level === "essential" ? "border-amber bg-amber-soft" : "border-primary bg-primary-soft",
              )}
            >
              <Rich text={chapter.takeaway} />
              {said && (
                <small className="mt-0.5 block text-xs font-semibold text-muted-foreground">
                  {said.kind === "many" ? t("project.course.saidByMany", { count: said.count }) : said.label}
                </small>
              )}
            </div>
          )}
          <div className={cn(figure && "grid items-start gap-5 md:grid-cols-[1.25fr_1fr]")}>
            <div className="flex flex-col gap-2 leading-relaxed">
              {chapter.principle && (
                <p>
                  <span className="font-extrabold text-primary">{t("project.course.principle")}</span>{" "}
                  <Rich text={chapter.principle} />
                </p>
              )}
              {chapter.example && (
                <p>
                  <span className="font-extrabold text-primary">{t("project.course.example")}</span>{" "}
                  <Rich text={chapter.example} />
                </p>
              )}
            </div>
            {figure && (
              <ChapterFigure projectId={projectId} chapterId={chapter.id} figure={figure} sources={sources} onPrefs={onPrefs} canChange={chapter.moments.length > 1} />
            )}
          </div>
          {!figure && hasMoments && <AddFigure projectId={projectId} chapterId={chapter.id} onPrefs={onPrefs} />}
          {chapter.compare && (chapter.compare.avoid || chapter.compare.prefer) && (
            <div className="mt-3 grid gap-3 text-sm sm:grid-cols-2">
              {chapter.compare.avoid && (
                <div className="rounded-xl bg-recording-soft px-3 py-2.5">
                  <b className="mb-1 block text-xs tracking-[0.05em] text-recording uppercase">{t("project.course.avoid")}</b>
                  <Rich text={chapter.compare.avoid} />
                </div>
              )}
              {chapter.compare.prefer && (
                <div className="rounded-xl bg-cleaned-soft px-3 py-2.5">
                  <b className="mb-1 block text-xs tracking-[0.05em] text-cleaned uppercase">{t("project.course.prefer")}</b>
                  <Rich text={chapter.compare.prefer} />
                </div>
              )}
            </div>
          )}
          {chapter.actions.length > 0 && (
            <div className="mt-3 rounded-xl bg-cleaned-soft px-4 py-2.5">
              <span className="font-extrabold text-cleaned">{t("project.course.apply")}</span>
              <ol className="mt-1 list-decimal pl-5">
                {chapter.actions.map((a, i) => (
                  <li key={i}>
                    <Rich text={a} />
                  </li>
                ))}
              </ol>
            </div>
          )}
          {chapter.details.length > 0 && (
            <details className="mt-2.5 text-sm text-muted-foreground">
              <summary className="cursor-pointer font-bold">{t("project.course.details")}</summary>
              {chapter.details.map((d, i) => (
                <p key={i} className="mt-1.5">
                  <Rich text={d} />
                </p>
              ))}
            </details>
          )}
        </>
      )}

      {chipList.length > 0 && (
        <p className="mt-3 flex flex-wrap items-center gap-1 text-xs text-muted-foreground">
          <span className="mr-0.5">{t("project.course.chips")}</span>
          {chipList.map((c, i) => (
            <SourceChip
              key={i}
              sref={c.ref}
              sources={sources}
              label={c.label}
              className="border bg-card px-2 text-xs font-semibold"
            />
          ))}
        </p>
      )}
    </Card>
  );
}

function ChapterFigure({
  projectId,
  chapterId,
  figure,
  sources,
  canChange,
  onPrefs,
}: {
  projectId: string;
  chapterId: string;
  figure: Figure;
  sources: readonly ProjectSource[];
  canChange: boolean;
  onPrefs(prefs: ProjectPrefs): void;
}) {
  const t = useT();
  const [src, setSrc] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let current = true;
    setSrc(null);
    projectsApi
      .frame(projectId, figure.file)
      .then((url) => current && setSrc(url))
      .catch(() => undefined);
    return () => {
      current = false;
    };
  }, [projectId, figure.file]);
  const source = sources.find((s) => s.id === figure.source_id);
  const time = anchorLabel({ kind: "time", t: figure.t }) ?? "";
  const caption = t("project.course.figure", { title: source?.title ?? "?", time });
  const act = (p: Promise<ProjectPrefs>) => {
    setBusy(true);
    void p
      .then(onPrefs)
      .catch((e) => toast.error(errorMessage(e)))
      .finally(() => setBusy(false));
  };
  return (
    <figure className="m-0">
      <div className="relative aspect-video overflow-hidden rounded-xl bg-muted">
        {src && <img src={src} alt={caption} className="size-full object-cover" />}
        <span className="absolute right-2 bottom-2 rounded bg-foreground/80 px-1.5 py-0.5 text-[11px] font-semibold text-background">
          ▶ {time}
        </span>
        {busy && (
          <span className="absolute inset-0 grid place-items-center bg-background/60">
            <LoaderCircle className="size-5 animate-spin text-primary" aria-label={t("project.course.figureBusy")} />
          </span>
        )}
      </div>
      <figcaption className="mt-1.5 text-xs text-muted-foreground">
        {caption}
        {canChange && (
          <>
            {" · "}
            <button
              type="button"
              disabled={busy}
              className="underline underline-offset-2 hover:text-foreground"
              onClick={() => act(projectsApi.changeFigure(projectId, chapterId))}
            >
              {t("project.course.figureChange")}
            </button>
          </>
        )}
        {" · "}
        <button
          type="button"
          disabled={busy}
          className="underline underline-offset-2 hover:text-foreground"
          onClick={() => act(projectsApi.removeFigure(projectId, chapterId))}
        >
          {t("project.course.figureRemove")}
        </button>
      </figcaption>
    </figure>
  );
}

function AddFigure({
  projectId,
  chapterId,
  onPrefs,
}: {
  projectId: string;
  chapterId: string;
  onPrefs(prefs: ProjectPrefs): void;
}) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  return (
    <button
      type="button"
      disabled={busy}
      className="mt-2 inline-flex items-center gap-1.5 text-xs text-muted-foreground underline underline-offset-2 hover:text-foreground"
      onClick={() => {
        setBusy(true);
        void projectsApi
          .changeFigure(projectId, chapterId)
          .then(onPrefs)
          .catch((e) => toast.error(errorMessage(e)))
          .finally(() => setBusy(false));
      }}
    >
      {busy && <LoaderCircle className="size-3 animate-spin" aria-hidden />}
      {busy ? t("project.course.figureBusy") : t("project.course.figureAdd")}
    </button>
  );
}
