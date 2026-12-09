// Screens whose engine is not wired yet (phases from docs/04-plan-action.md):
// Bibliothèque, Importer, and the Réunion / Compte rendu previews built from
// the mockup (docs/design/maquette-v2). The previews say so, their actions
// are disabled and their content is the mockup's example.

import { ArrowRight, FileAudio, LibraryBig, Link2, Pause, Users } from "lucide-react";
import { useId, useState } from "react";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/misc";
import { useT } from "@/lib/preferences";
import { hrefOf } from "@/lib/routes";
import { cn } from "@/lib/utils";
import { EmptyState, PreviewBadge, PreviewNotice, ScreenFrame, ScreenHeader } from "./EmptyState";
import { EXAMPLE_MEETING, type ExampleTone } from "./previewExamples";

const SPEAKER_TONE: Record<ExampleTone, string> = {
  primary: "text-primary",
  amber: "text-amber",
  cleaned: "text-cleaned",
};

function PreviewLink({ to, children }: { to: "summary" | "meeting"; children: React.ReactNode }) {
  return (
    <a
      href={hrefOf(to)}
      className="inline-flex w-fit items-center gap-1.5 rounded-sm font-semibold text-primary no-underline outline-none hover:text-primary-hover hover:underline focus-visible:ring-[3px] focus-visible:ring-ring/50"
    >
      {children}
      <ArrowRight className="size-4" aria-hidden />
    </a>
  );
}

export function LibraryScreen() {
  const t = useT();
  return (
    <EmptyState icon={LibraryBig} title={t("library.title")} description={t("library.empty")} phase={2}>
      <PreviewLink to="summary">{t("library.examplePreview")}</PreviewLink>
    </EmptyState>
  );
}

export function ImportScreen() {
  const t = useT();
  const sources = [
    { icon: FileAudio, title: t("import.file"), hint: t("import.fileHint") },
    { icon: Link2, title: t("import.url"), hint: t("import.urlHint") },
  ];
  return (
    <ScreenFrame>
      <ScreenHeader title={t("import.title")} subtitle={t("import.empty")} back="home" />
      <div className="grid gap-5 sm:grid-cols-2">
        {sources.map(({ icon: Icon, title, hint }) => (
          <div
            key={title}
            aria-disabled
            className="flex flex-col items-start gap-3 rounded-2xl border border-dashed border-input px-6 py-6 text-left"
          >
            <span className="flex size-12 items-center justify-center rounded-full bg-cleaned-soft text-cleaned">
              <Icon className="size-5" strokeWidth={1.8} aria-hidden />
            </span>
            <span className="text-base font-bold">{title}</span>
            <span className="text-sm text-muted-foreground">{hint}</span>
            <Badge variant="outline">{t("empty.comingIn", { phase: 2 })}</Badge>
          </div>
        ))}
      </div>
    </ScreenFrame>
  );
}

// ------------------------------------------------------------- Réunion

export function MeetingScreen() {
  const t = useT();
  const id = useId();
  const [drawer, setDrawer] = useState(false);
  const ex = EXAMPLE_MEETING;
  const lines = ex.lines;

  return (
    <ScreenFrame>
      <ScreenHeader
        title={t("meeting.title")}
        back="home"
        badge={<PreviewBadge />}
        actions={
          <Button disabled>
            <Users aria-hidden />
            {t("meeting.start")}
          </Button>
        }
      />
      <PreviewNotice>
        <p>{t("meeting.preview")}</p>
        <PreviewLink to="summary">{t("meeting.seeSummary")}</PreviewLink>
      </PreviewNotice>

      {/* The mockup's meeting view, with its example content. */}
      <section
        aria-label={t("meeting.transcript")}
        className="flex flex-col gap-10 rounded-2xl border border-dashed border-input px-4 pt-5 pb-8 sm:px-8"
      >
        <div className="flex flex-wrap items-center gap-3">
          <span className="min-w-0 basis-full font-semibold text-soft-foreground sm:basis-auto">{ex.title}</span>
          <span className="flex items-center gap-2.5 rounded-full bg-recording-soft px-4 py-2 font-bold text-recording tabular-nums">
            <span className="size-2.5 rounded-full bg-recording" aria-hidden />
            {t("meeting.status")} · {ex.elapsed}
          </span>
          <span className="flex-1" />
          <Button variant="secondary" size="icon" disabled aria-label={t("meeting.pause")}>
            <Pause className="fill-current" aria-hidden />
          </Button>
          <Button disabled>{t("meeting.finish")}</Button>
        </div>

        <div className="mx-auto flex w-full max-w-[42.5rem] flex-col gap-9 text-[1.1875rem] leading-[1.75]">
          {lines.map((line, i) => (
            <div
              key={line.speaker}
              // Older sentences fade out, the current one stays in full ink.
              className={cn(i === lines.length - 3 && "opacity-70", i === lines.length - 2 && "opacity-85")}
            >
              <p className={cn("mb-1 text-sm font-bold", SPEAKER_TONE[line.tone])}>{line.speaker}</p>
              <p>
                {line.text}
                {"provisional" in line && <span className="text-muted-foreground"> {line.provisional}</span>}
              </p>
            </div>
          ))}
        </div>

        <div className="flex flex-col items-center gap-3">
          {drawer && (
            <div
              id={`${id}-spotted`}
              className="flex w-full max-w-[32.5rem] flex-col gap-3.5 rounded-2xl border border-transparent bg-card px-6 py-5 shadow-float dark:border-border"
            >
              <p className="font-bold">{t("meeting.actionsTitle")}</p>
              <ul className="flex flex-col gap-2.5">
                {ex.spotted.map((s) => (
                  <li key={s} className="flex items-center gap-3">
                    <span className="size-2 shrink-0 rounded-full bg-primary" aria-hidden />
                    {s}
                  </li>
                ))}
              </ul>
            </div>
          )}
          <button
            type="button"
            onClick={() => setDrawer((d) => !d)}
            aria-expanded={drawer}
            aria-controls={`${id}-spotted`}
            className="flex min-h-11 items-center gap-2.5 rounded-full border border-transparent bg-card px-5 font-semibold text-foreground shadow-soft transition-colors outline-none hover:bg-muted focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:border-border"
          >
            <span className="flex h-6 min-w-6 items-center justify-center rounded-full bg-primary-soft px-1.5 text-[13px] font-bold text-primary">
              {ex.spotted.length}
            </span>
            {drawer ? t("meeting.actionsHide") : t("meeting.actions")}
          </button>
        </div>
      </section>
    </ScreenFrame>
  );
}

// -------------------------------------------------------- Compte rendu

type SummaryTab = "summary" | "transcript";

export function SummaryScreen() {
  const t = useT();
  const id = useId();
  const [tab, setTab] = useState<SummaryTab>("summary");
  const ex = EXAMPLE_MEETING;
  const tabs: SummaryTab[] = ["summary", "transcript"];

  return (
    <ScreenFrame>
      <ScreenHeader
        title={t("summary.title")}
        back="library"
        badge={<PreviewBadge />}
        actions={
          <Button variant="secondary" disabled>
            {t("summary.export")}
          </Button>
        }
      />
      <PreviewNotice>
        <p>{t("summary.preview")}</p>
      </PreviewNotice>

      <div className="flex flex-col gap-10 rounded-2xl border border-dashed border-input px-4 py-8 sm:px-8">
        <div className="flex flex-col gap-2.5">
          <h2 className="text-[2rem] leading-tight font-bold tracking-[-0.01em]">{ex.title}</h2>
          <p className="text-muted-foreground">{ex.meta}</p>
        </div>

        <div role="tablist" aria-label={t("summary.view")} className="flex w-fit gap-1 rounded-full bg-muted p-1">
          {tabs.map((k) => (
            <button
              key={k}
              id={`${id}-tab-${k}`}
              type="button"
              role="tab"
              aria-selected={tab === k}
              aria-controls={`${id}-panel`}
              onClick={() => setTab(k)}
              className={cn(
                "min-h-10 rounded-full px-5 text-[15px] transition-colors outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50",
                tab === k
                  ? "bg-card font-bold text-foreground shadow-[0_1px_3px_rgb(43_39_34/0.12)]"
                  : "text-soft-foreground hover:text-foreground",
              )}
            >
              {t(`summary.tab.${k}`)}
            </button>
          ))}
        </div>

        <div id={`${id}-panel`} role="tabpanel" aria-labelledby={`${id}-tab-${tab}`} className="flex flex-col gap-10">
          {tab === "summary" ? (
            <>
              <section
                aria-label={t("summary.brief")}
                className="rounded-2xl border border-transparent bg-card p-6 shadow-soft sm:p-8 dark:border-border/70"
              >
                <p className="text-xl leading-[1.7]">
                  {ex.brief.map((part) =>
                    "strong" in part ? <strong key={part.text}>{part.text}</strong> : part.text,
                  )}
                </p>
              </section>

              <section aria-labelledby={`${id}-todo`} className="flex flex-col gap-1.5">
                <h3 id={`${id}-todo`} className="mb-2 text-xl font-bold">
                  {t("summary.todo")}
                </h3>
                {ex.todo.map(({ task, who }) => (
                  <label
                    key={task}
                    className="flex min-h-14 cursor-pointer flex-wrap items-center gap-x-3.5 gap-y-1 rounded-lg bg-card px-4 py-2 dark:bg-surface"
                  >
                    <input type="checkbox" className="size-5 accent-primary" />
                    <span className="min-w-0 flex-1">{task}</span>
                    <span className="text-sm text-muted-foreground">{who}</span>
                  </label>
                ))}
              </section>

              <details className="group rounded-lg bg-surface px-4 py-1">
                <summary className="flex min-h-12 cursor-pointer items-center rounded-sm font-semibold outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50">
                  {t("summary.decisions", { count: ex.decisions.length })}
                </summary>
                <ul className="flex list-disc flex-col gap-2 pb-4 pl-5 leading-relaxed text-soft-foreground">
                  {ex.decisions.map((d) => (
                    <li key={d}>{d}</li>
                  ))}
                </ul>
              </details>

              <p className="flex items-center gap-2.5 text-sm text-muted-foreground">
                <span className="size-2 rounded-full bg-live" aria-hidden />
                {t("summary.unclear", { count: ex.unclear })}
              </p>
            </>
          ) : (
            <div className="flex flex-col gap-7 text-[1.0625rem] leading-[1.75]">
              {ex.lines.map((line) => (
                <div key={line.speaker}>
                  <p className={cn("mb-1 text-sm font-bold", SPEAKER_TONE[line.tone])}>{line.speaker}</p>
                  <p>
                    {line.text}
                    {"provisional" in line && ` ${line.provisional}`}
                  </p>
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    </ScreenFrame>
  );
}
