// « Compte rendu » of a library transcript (`#summary/<id>`,
// docs/design/maquette-v2/CompteRendu.dc.html): title and details, then two
// tabs — Résumé (the summary when the local AI produced one, an honest note
// otherwise) and Transcription (segments with times and speakers) — and one
// « Exporter » button. Without an id (`#summary`), the mockup's example is
// shown, marked as such.

import { FileText, LoaderCircle, MoreHorizontal, Pencil, RotateCcw, Sparkles, Trash2 } from "lucide-react";
import { useCallback, useEffect, useId, useState } from "react";
import { toast } from "sonner";
import { ExportMenu } from "@/components/library/ExportMenu";
import { DeleteDialog, RenameDialog } from "@/components/library/ItemDialogs";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import type { MessageKey } from "@/i18n/messages";
import { errorMessage, libraryApi } from "@/lib/libraryApi";
import { clock, durationLabel, longDate, speakerNames, transcriptLines } from "@/lib/libraryView";
import { type TFunction, usePreferences, useT } from "@/lib/preferences";
import { hrefOf, transcriptIdFromHash, transcriptQueryFromHash } from "@/lib/routes";
import { SummaryReadiness } from "@/components/SummaryReadiness";
import { type SummaryJob, summaryPercent, useSummaryJob } from "@/lib/summaryJob";
import { useHash, useLibraryVersion } from "@/lib/useLibrary";
import { cn } from "@/lib/utils";
import type { Summary, Transcript } from "@/types/core";
import type { StoredTranscript } from "@/types/library";
import { BackLink, PreviewNotice, ScreenFrame } from "./EmptyState";
import { SummaryScreen as SummaryPreview } from "./PlaceholderScreens";

type Tab = "summary" | "transcript";

/** Speaker colours, in order of appearance. */
const TONES = ["text-primary", "text-amber", "text-cleaned", "text-recording"];

export function TranscriptScreen() {
  const hash = useHash();
  const id = transcriptIdFromHash(hash);
  const query = transcriptQueryFromHash(hash);
  if (id === null) return <SummaryPreview />;
  return <TranscriptView key={id} id={id} at={query.t} initialTab={query.tab} />;
}

function speakersLine(t: TFunction, names: string[]): string | null {
  const [a, b] = names;
  if (!a) return null;
  if (!b) return t("lib.speakers.one", { a });
  if (names.length === 2) return t("lib.speakers.two", { a, b });
  if (names.length === 3) return t("lib.speakers.three", { a, b });
  return t("lib.speakers.many", { a, b, count: names.length - 2 });
}

function sourceLine(t: TFunction, transcript: Transcript): string | null {
  const source = transcript.source;
  if (source.kind === "file") {
    const name = source.path.split(/[/\\]/).pop() ?? source.path;
    return t("transcript.source.file", { name });
  }
  if (source.kind === "url") return t("transcript.source.url");
  return null;
}

function TranscriptView({
  id,
  at,
  initialTab,
}: {
  id: string;
  /** Time to show (a source chip of a project report). */
  at: number | null;
  initialTab: Tab | null;
}) {
  const t = useT();
  const { locale } = usePreferences();
  const version = useLibraryVersion();
  const [stored, setStored] = useState<StoredTranscript | null | undefined>(undefined);
  const [error, setError] = useState<string | null>(null);
  const [tab, setTab] = useState<Tab | null>(at !== null ? "transcript" : initialTab);
  const [renaming, setRenaming] = useState(false);
  const [deleting, setDeleting] = useState(false);
  // Time to show in the transcript (a clicked timestamp of the summary).
  const [jump, setJump] = useState<{ t: number } | null>(at !== null ? { t: at } : null);
  // Another chip of the same transcript: the hash changes, not the id.
  useEffect(() => {
    if (at === null) return;
    setJump({ t: at });
    setTab("transcript");
  }, [at]);
  const tabsId = useId();
  const onSummaryError = useCallback((message: string) => toast.error(message), []);
  const job = useSummaryJob(id, onSummaryError);

  useEffect(() => {
    let cancelled = false;
    libraryApi
      .get(id)
      .then((s) => {
        if (cancelled) return;
        setStored(s);
        setError(null);
      })
      .catch((e) => !cancelled && setError(errorMessage(e)));
    return () => {
      cancelled = true;
    };
  }, [id, version]);

  if (error) {
    return (
      <ScreenFrame>
        <BackLink to="library" className="-ml-2" />
        <p role="alert" className="rounded-lg bg-recording-soft px-4 py-3 text-recording">
          {t("lib.error", { error })}
        </p>
      </ScreenFrame>
    );
  }
  if (stored === undefined) {
    return (
      <ScreenFrame>
        <BackLink to="library" className="-ml-2" />
        <p className="text-muted-foreground">{t("lib.loading")}</p>
      </ScreenFrame>
    );
  }
  if (stored === null) {
    return (
      <ScreenFrame>
        <BackLink to="library" className="-ml-2" />
        <div className="flex flex-col items-start gap-4 rounded-2xl bg-surface px-6 py-10">
          <p className="text-lg font-bold">{t("transcript.notFound")}</p>
          <Button asChild variant="secondary">
            <a href={hrefOf("library")} className="no-underline">
              {t("transcript.backToLibrary")}
            </a>
          </Button>
        </div>
      </ScreenFrame>
    );
  }

  const { item, transcript } = stored;
  const fresh = job.status?.phase === "finished" ? job.status.summary : null;
  const summary = fresh ?? transcript.summary;
  const summaryRunning = job.status?.phase === "running";
  const current: Tab = tab ?? (summary || summaryRunning || transcript.source.kind === "url" ? "summary" : "transcript");
  const goTo = (t: number) => {
    setJump({ t });
    setTab("transcript");
  };
  const meta = [longDate(item.created_at, locale)];
  if (item.duration > 0) meta.push(durationLabel(item.duration));
  meta.push(t(`lib.origin.${item.origin}` as MessageKey));
  const details = [sourceLine(t, transcript), speakersLine(t, speakerNames(transcript))].filter(Boolean);
  const tabs: Tab[] = ["summary", "transcript"];

  return (
    <ScreenFrame>
      <header className="flex flex-wrap items-center justify-between gap-3">
        <BackLink to="library" className="-ml-2" />
        <div className="flex items-center gap-2">
          <ExportMenu id={item.id} />
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="ghost" size="icon" aria-label={t("lib.actions", { title: item.title })}>
                <MoreHorizontal aria-hidden />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuItem onSelect={() => setRenaming(true)}>
                <Pencil aria-hidden />
                {t("lib.rename")}
              </DropdownMenuItem>
              <DropdownMenuItem variant="destructive" onSelect={() => setDeleting(true)}>
                <Trash2 aria-hidden />
                {t("lib.delete")}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
      </header>

      {libraryApi.demo && (
        <PreviewNotice>
          <p>{t("lib.demo")}</p>
        </PreviewNotice>
      )}

      <div className="flex flex-col gap-2.5">
        <h1 className="text-[1.875rem] leading-tight font-bold tracking-[-0.01em] break-words sm:text-[2rem]">
          {item.title}
        </h1>
        <p className="text-muted-foreground first-letter:uppercase">{meta.join(" · ")}</p>
        {details.length > 0 && <p className="text-sm text-muted-foreground">{details.join(" · ")}</p>}
      </div>

      <div role="tablist" aria-label={t("summary.view")} className="flex w-fit gap-1 rounded-full bg-muted p-1">
        {tabs.map((k) => (
          <button
            key={k}
            id={`${tabsId}-tab-${k}`}
            type="button"
            role="tab"
            aria-selected={current === k}
            aria-controls={`${tabsId}-panel`}
            onClick={() => setTab(k)}
            className={cn(
              "min-h-10 rounded-full px-5 text-[15px] transition-colors outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50",
              current === k
                ? "bg-card font-bold text-foreground shadow-[0_1px_3px_rgb(43_39_34/0.12)]"
                : "text-soft-foreground hover:text-foreground",
            )}
          >
            {t(`summary.tab.${k}`)}
          </button>
        ))}
      </div>

      <div
        id={`${tabsId}-panel`}
        role="tabpanel"
        aria-labelledby={`${tabsId}-tab-${current}`}
        className="flex flex-col gap-10"
      >
        {current === "summary" ? (
          <>
            <SummaryJobView job={job} hasSummary={summary !== null} />
            {summary ? (
              <SummaryPanel summary={summary} transcript={transcript} onJump={goTo} />
            ) : (
              !summaryRunning &&
              (job.queued ? (
                <div className="flex flex-col gap-4">
                  <p role="status" className="flex items-center gap-2 rounded-2xl bg-surface px-6 py-5 font-semibold">
                    <LoaderCircle className="size-4 animate-spin text-primary" aria-hidden />
                    {t("summary.queued")}
                  </p>
                  {!job.demo && <SummaryReadiness />}
                </div>
              ) : (
                <div className="flex flex-col items-start gap-4 rounded-2xl bg-surface px-6 py-7">
                  <span className="flex size-12 items-center justify-center rounded-full bg-card text-primary shadow-soft">
                    <Sparkles className="size-5" strokeWidth={1.8} aria-hidden />
                  </span>
                  <div className="flex flex-col gap-1.5">
                    <p className="text-lg font-bold">{t("transcript.noSummary")}</p>
                    <p className="text-[15px] leading-relaxed text-soft-foreground">{t("transcript.noSummaryHint")}</p>
                  </div>
                  <div className="flex flex-wrap gap-2">
                    <Button onClick={() => void job.start()} disabled={job.availability?.ready === false}>
                      <Sparkles aria-hidden />
                      {t("transcript.summarize")}
                    </Button>
                    <Button variant="secondary" onClick={() => setTab("transcript")}>
                      <FileText aria-hidden />
                      {t("transcript.readTranscript")}
                    </Button>
                  </div>
                  {job.availability?.ready === false && job.status?.phase !== "failed" && <SummaryReadiness />}
                </div>
              ))
            )}
          </>
        ) : (
          <TranscriptPanel transcript={transcript} jump={jump} />
        )}
      </div>

      <RenameDialog
        item={renaming ? item : null}
        onOpenChange={setRenaming}
        onRenamed={(renamed) => setStored({ ...stored, item: renamed, transcript: { ...transcript, title: renamed.title } })}
      />
      <DeleteDialog
        item={deleting ? item : null}
        onOpenChange={setDeleting}
        onDeleted={() => {
          window.location.hash = hrefOf("library");
        }}
      />
    </ScreenFrame>
  );
}

/** Progress, failure or « Régénérer » of the local AI summary. */
function SummaryJobView({ job, hasSummary }: { job: SummaryJob; hasSummary: boolean }) {
  const t = useT();
  const s = job.status;
  if (s?.phase === "running") {
    const blocks = Math.max(1, s.total > 1 ? s.total - 1 : s.total);
    const label =
      s.step === "analysing"
        ? t("transcript.summaryStep.analysing", { index: Math.min(s.done + 1, blocks), count: blocks })
        : t(`transcript.summaryStep.${s.step ?? "loading_model"}` as MessageKey);
    return (
      <section
        aria-live="polite"
        className="flex flex-col gap-3 rounded-2xl bg-surface px-6 py-6"
      >
        <div className="flex flex-wrap items-center justify-between gap-3">
          <p className="flex items-center gap-2 font-semibold">
            <LoaderCircle className="size-4 animate-spin text-primary" aria-hidden />
            {label}
          </p>
          <Button variant="outline" size="sm" onClick={() => void job.cancel()}>
            {t("transcript.summaryCancel")}
          </Button>
        </div>
        <Progress value={summaryPercent(s)} aria-label={label} />
        {s.model && (
          <p className="text-sm text-muted-foreground">
            {t("transcript.summaryModel", { model: s.model, placement: s.placement ?? "" })}
          </p>
        )}
        {s.automatic && <p className="text-sm text-muted-foreground">{t("transcript.summaryAuto")}</p>}
      </section>
    );
  }
  return (
    <>
      {s?.phase === "failed" && (
        <div role="alert" className="flex flex-col items-start gap-3 rounded-lg bg-recording-soft px-4 py-3">
          <p className="text-recording">{t("transcript.summaryFailed", { error: s.error ?? "" })}</p>
          {s.missing.length > 0 && !job.demo && <SummaryReadiness />}
        </div>
      )}
      {s?.phase === "cancelled" && <p className="text-sm text-muted-foreground">{t("transcript.summaryCancelled")}</p>}
      {hasSummary && (
        <div className="flex justify-end">
          <Button variant="outline" size="sm" onClick={() => void job.start()} disabled={job.availability?.ready === false}>
            <RotateCcw aria-hidden />
            {t("transcript.resummarize")}
          </Button>
        </div>
      )}
    </>
  );
}

/** A timestamp of the summary: shows that moment in the transcript. */
function TimeLink({ t0, onJump }: { t0: number; onJump(t: number): void }) {
  const t = useT();
  return (
    <button
      type="button"
      onClick={() => onJump(t0)}
      aria-label={t("transcript.jumpTo", { time: clock(t0) })}
      className="w-14 shrink-0 rounded-sm text-left text-sm font-semibold text-primary tabular-nums underline-offset-4 outline-none hover:underline focus-visible:ring-[3px] focus-visible:ring-ring/50"
    >
      {clock(t0)}
    </button>
  );
}

function SummaryPanel({
  summary,
  transcript,
  onJump,
}: {
  summary: Summary;
  transcript: Transcript;
  onJump(t: number): void;
}) {
  const t = useT();
  const id = useId();
  // Decisions and open questions, folded together as in the mockup.
  const secondary = [
    ...summary.decisions.map((text) => ({ key: `d-${text}`, kind: t("transcript.decision"), text })),
    ...summary.open_questions.map((text) => ({ key: `q-${text}`, kind: t("transcript.question"), text })),
  ];
  return (
    <>
      {summary.overview.trim() && (
        <section
          aria-label={t("summary.brief")}
          className="rounded-2xl border border-transparent bg-card p-6 shadow-soft sm:p-8 dark:border-border/70"
        >
          <p className="text-xl leading-[1.7]">{summary.overview}</p>
        </section>
      )}

      {summary.actions.length > 0 && (
        <section aria-labelledby={`${id}-todo`} className="flex flex-col gap-1.5">
          <h2 id={`${id}-todo`} className="mb-2 text-xl font-bold">
            {t("summary.todo")}
          </h2>
          {summary.actions.map((a) => (
            <label
              key={`${a.what}-${a.owner ?? ""}`}
              className="flex min-h-14 cursor-pointer flex-wrap items-center gap-x-3.5 gap-y-1 rounded-lg bg-card px-4 py-2 dark:bg-surface"
            >
              <input type="checkbox" className="size-5 accent-primary" />
              <span className="min-w-0 flex-1">{a.what}</span>
              {a.t !== null && <TimeLink t0={a.t} onJump={onJump} />}
              <span className="text-sm text-muted-foreground">
                {[a.owner, a.due].filter((x) => x && x.trim()).join(" · ")}
              </span>
            </label>
          ))}
        </section>
      )}

      {summary.key_points.length > 0 && (
        <section aria-labelledby={`${id}-points`} className="flex flex-col gap-3">
          <h2 id={`${id}-points`} className="text-xl font-bold">
            {t("transcript.keyPoints")}
          </h2>
          <ul className="flex list-disc flex-col gap-2 pl-5 leading-relaxed">
            {summary.key_points.map((p) => (
              <li key={p}>{p}</li>
            ))}
          </ul>
        </section>
      )}

      {secondary.length > 0 && (
        <details className="group rounded-lg bg-surface px-4 py-1">
          <summary className="flex min-h-12 cursor-pointer items-center rounded-sm font-semibold outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50">
            {t("summary.decisions", { count: secondary.length })}
          </summary>
          <ul className="flex list-disc flex-col gap-2 pb-4 pl-5 leading-relaxed text-soft-foreground">
            {secondary.map((d) => (
              <li key={d.key}>
                <span className="font-semibold text-foreground">{d.kind}</span> {d.text}
              </li>
            ))}
          </ul>
        </details>
      )}

      {(summary.sections ?? []).length > 0 && (
        <section aria-labelledby={`${id}-outline`} className="flex flex-col gap-2">
          <h2 id={`${id}-outline`} className="text-xl font-bold">
            {t("transcript.outline")}
          </h2>
          <ol className="flex flex-col gap-1">
            {(summary.sections ?? []).map((sec) => (
              <li key={`${sec.t0}-${sec.title}`} className="flex gap-3 rounded-lg px-1 py-2">
                <TimeLink t0={sec.t0} onJump={onJump} />
                <div className="min-w-0 flex-1">
                  <p className="font-semibold">{sec.title}</p>
                  <p className="leading-relaxed text-soft-foreground">{sec.text}</p>
                </div>
              </li>
            ))}
          </ol>
        </section>
      )}

      {transcript.chapters.length > 0 && <Chapters transcript={transcript} />}
    </>
  );
}

function Chapters({ transcript }: { transcript: Transcript }) {
  const t = useT();
  const id = useId();
  return (
    <section aria-labelledby={`${id}-chapters`} className="flex flex-col gap-2">
      <h2 id={`${id}-chapters`} className="text-lg font-bold">
        {t("transcript.chapters")}
      </h2>
      <ol className="flex flex-col gap-1">
        {transcript.chapters.map((c) => (
          <li key={`${c.t0}-${c.title}`} className="flex gap-3 rounded-lg px-1 py-1.5">
            <span className="w-14 shrink-0 text-sm text-muted-foreground tabular-nums">{clock(c.t0)}</span>
            <span>{c.title}</span>
          </li>
        ))}
      </ol>
    </section>
  );
}

function TranscriptPanel({ transcript, jump }: { transcript: Transcript; jump: { t: number } | null }) {
  const t = useT();
  const lines = transcriptLines(transcript);
  useEffect(() => {
    if (jump === null) return;
    // The last line that starts at or before the time.
    const rows = Array.from(document.querySelectorAll<HTMLElement>("[data-t0]"));
    const row = rows.filter((r) => Number(r.dataset.t0) <= jump.t + 0.5).pop() ?? rows[0];
    row?.scrollIntoView?.({ block: "center" });
    row?.focus({ preventScroll: true });
  }, [jump]);
  if (lines.length === 0) {
    return <p className="rounded-lg bg-surface px-4 py-4 text-soft-foreground">{t("transcript.emptyText")}</p>;
  }
  return (
    <div className="flex flex-col gap-6">
      {!transcript.summary && transcript.chapters.length > 0 && <Chapters transcript={transcript} />}
      <div className="flex flex-col gap-6 text-[1.0625rem] leading-[1.75]">
        {lines.map((line) => (
          <div
            key={line.key}
            data-t0={line.t0 ?? undefined}
            tabIndex={-1}
            className={cn("rounded-sm outline-none focus:bg-primary/5", line.continued && "-mt-3")}
          >
            {(line.speaker || line.t0 !== null) && !line.continued && (
              <p className="mb-1 flex items-baseline gap-2.5 text-sm">
                {line.speaker && (
                  <span className={cn("font-bold", TONES[(line.tone ?? 0) % TONES.length])}>{line.speaker}</span>
                )}
                {line.t0 !== null && (
                  <span className="text-muted-foreground tabular-nums">{clock(line.t0)}</span>
                )}
              </p>
            )}
            {line.continued && line.t0 !== null && (
              <p className="mb-0.5 text-sm text-muted-foreground tabular-nums">{clock(line.t0)}</p>
            )}
            <p>{line.text}</p>
          </div>
        ))}
      </div>
    </div>
  );
}
