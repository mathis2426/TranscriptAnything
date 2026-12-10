// « Un fichier ou une vidéo » (route #import): a local audio/video file or a
// YouTube link → transcript, all on this computer (Rust: src-tauri/src/import,
// ta-media, ta-pipeline::batch). UI v2 (docs/design/maquette-v2).

import {
  ArrowDownToLine,
  Check,
  CircleAlert,
  Copy,
  Download,
  FileAudio,
  Link2,
  LoaderCircle,
  RotateCcw,
  Share,
  X,
} from "lucide-react";
import { type DragEvent, useCallback, useEffect, useId, useState } from "react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Badge, Card, Input, Label } from "@/components/ui/misc";
import { Progress } from "@/components/ui/progress";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import type { MessageKey } from "@/i18n/messages";
import {
  DEFAULT_IMPORT_OPTIONS,
  type ImportModel,
  type ImportOptions,
  type ImportSource,
  type ImportState,
  type ImportStatus,
  type StepState,
  etaMinutes,
  fileName,
  formatClock,
  looksLikeYoutubeUrl,
  segmentText,
  shownSegments,
  stepStates,
  transcriptText,
} from "@/lib/importJob";
import { SummaryReadiness } from "@/components/SummaryReadiness";
import { hrefOfTranscript, hrefOfTranscriptAt } from "@/lib/routes";
import { useImportJob } from "@/lib/useImportJob";
import { useT } from "@/lib/preferences";
import { hrefOf } from "@/lib/routes";
import { cn } from "@/lib/utils";
import type { LanguageProfile, Segment } from "@/types/core";
import { ScreenFrame, ScreenHeader } from "./EmptyState";

type T = ReturnType<typeof useT>;

/** Profiles a file can be transcribed with (« Autre langue » comes later). */
const PROFILES = ["fr_en_mixed", "french", "english"] as const;
type ImportProfile = (typeof PROFILES)[number];

function asImportProfile(profile: LanguageProfile): ImportProfile {
  return profile.kind === "other" ? "fr_en_mixed" : profile.kind;
}

export function ImportScreen() {
  const t = useT();
  const [file, setFile] = useState<string | null>(null);
  const [url, setUrl] = useState("");

  const onError = useCallback((message: string) => toast.error(message), []);
  const onDrop = useCallback((path: string) => {
    setFile(path);
    setUrl("");
  }, []);
  const api = useImportJob(onError, onDrop);
  const status = api.state.status;
  const phase = status?.phase ?? "idle";
  const onNew = () => {
    setFile(null);
    setUrl("");
    api.reset();
  };

  // Importing means « summarise it »: once the text is there (subtitles or
  // local transcription), the Compte rendu opens on its Résumé tab, where
  // the summary the app started (or queued) shows its progress.
  const finishedId = phase === "finished" ? (status?.job_id ?? null) : null;
  const { demo, reset } = api;
  useEffect(() => {
    if (finishedId === null || demo) return;
    window.location.hash = hrefOfTranscriptAt(finishedId, { tab: "summary" });
    reset();
  }, [finishedId, demo, reset]);

  return (
    <ScreenFrame>
      <ScreenHeader
        title={t("importer.title")}
        subtitle={phase === "idle" ? t("importer.subtitle") : undefined}
        back="home"
        badge={api.demo ? <Badge variant="preview">{t("importer.demo")}</Badge> : undefined}
      />
      {status === null ? (
        <LoaderCircle className="mx-auto size-6 animate-spin text-muted-foreground" aria-hidden />
      ) : phase === "idle" ? (
        <div className="flex flex-col gap-6">
          {!api.demo && <SummaryReadiness />}
          <ImportForm
          t={t}
          status={status}
          file={file}
          url={url}
          onFile={(path) => {
            setFile(path);
            if (path !== null) setUrl("");
          }}
          onUrl={(text) => {
            setUrl(text);
            if (text !== "") setFile(null);
          }}
          pickFile={api.pickFile}
          models={api.models}
          start={api.start}
          demo={api.demo}
        />
        </div>
      ) : phase === "running" ? (
        <RunningView t={t} state={api.state} status={status} onCancel={() => void api.cancel()} />
      ) : phase === "finished" ? (
        <ResultView t={t} state={api.state} status={status} onNew={onNew} demo={api.demo} />
      ) : (
        <StoppedView t={t} status={status} onNew={onNew} />
      )}
    </ScreenFrame>
  );
}

// ------------------------------------------------------------------ form

function ImportForm({
  t,
  status,
  file,
  url,
  onFile,
  onUrl,
  pickFile,
  models: loadModels,
  start,
  demo,
}: {
  t: T;
  status: ImportStatus;
  file: string | null;
  url: string;
  onFile(path: string | null): void;
  onUrl(text: string): void;
  pickFile(): Promise<string | null>;
  models(profile: LanguageProfile): Promise<ImportModel[]>;
  start(source: ImportSource, profile: LanguageProfile, options: ImportOptions): Promise<boolean>;
  demo: boolean;
}) {
  const id = useId();
  const [useSubtitles, setUseSubtitles] = useState(DEFAULT_IMPORT_OPTIONS.use_subtitles);
  const [profile, setProfile] = useState<ImportProfile>(asImportProfile(status.profile));
  const [models, setModels] = useState<ImportModel[] | null>(null);
  const [over, setOver] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let current = true;
    setModels(null);
    loadModels({ kind: profile })
      .then((list) => current && setModels(list))
      .catch((e: unknown) => current && toast.error(String(e)));
    return () => {
      current = false;
    };
  }, [profile, loadModels]);

  const trimmed = url.trim();
  const urlInvalid = trimmed !== "" && !looksLikeYoutubeUrl(trimmed);
  const source: ImportSource | null =
    file !== null ? { kind: "file", path: file } : trimmed !== "" && !urlInvalid ? { kind: "url", url: trimmed } : null;
  const missing = models?.some((m) => m.required && !m.present) ?? false;
  // The video's subtitles need no speech model: a missing one does not
  // block (the job fails later only if there are no subtitles).
  const subtitlesFirst = source?.kind === "url" && useSubtitles;
  const canStart = source !== null && models !== null && (!missing || subtitlesFirst) && !busy;

  // Browser preview only: in the app, Tauri hands the dropped file's path to
  // the hook (`onDragDropEvent`), the page never sees the file itself.
  const drop = (e: DragEvent) => {
    e.preventDefault();
    setOver(false);
    const dropped = e.dataTransfer.files[0];
    if (demo && dropped) onFile(dropped.name);
  };

  return (
    <div className="flex flex-col gap-8">
      <section aria-labelledby={`${id}-file`} className="flex flex-col gap-5">
        <h2 id={`${id}-file`} className="sr-only">
          {t("importer.drop.title")}
        </h2>
        <div
          onDragOver={(e) => {
            e.preventDefault();
            setOver(true);
          }}
          onDragLeave={() => setOver(false)}
          onDrop={drop}
          className={cn(
            "flex flex-col items-center gap-4 rounded-2xl border-2 border-dashed px-6 py-9 text-center transition-colors",
            over ? "border-primary bg-primary-soft" : "border-input bg-card",
            file !== null && "border-solid border-cleaned/50",
          )}
        >
          <span
            className={cn(
              "flex size-14 items-center justify-center rounded-full",
              file !== null ? "bg-cleaned-soft text-cleaned" : "bg-primary-soft text-primary",
            )}
          >
            {file !== null ? (
              <FileAudio className="size-6" strokeWidth={1.8} aria-hidden />
            ) : (
              <ArrowDownToLine className="size-6" strokeWidth={1.8} aria-hidden />
            )}
          </span>
          {file !== null ? (
            <>
              <p className="max-w-full font-bold break-all" title={file}>
                {fileName(file)}
              </p>
              <div className="flex flex-wrap justify-center gap-2">
                <Button variant="outline" onClick={() => void pickFile().then((p) => p !== null && onFile(p))}>
                  {t("importer.drop.change")}
                </Button>
                <Button variant="ghost" onClick={() => onFile(null)}>
                  <X aria-hidden />
                  {t("importer.drop.clear")}
                </Button>
              </div>
            </>
          ) : (
            <>
              <div className="space-y-1">
                <p className="text-base font-bold">{t("importer.drop.title")}</p>
                <p className="text-sm text-muted-foreground">{t("importer.drop.hint")}</p>
              </div>
              <Button variant="outline" onClick={() => void pickFile().then((p) => p !== null && onFile(p))}>
                <FileAudio aria-hidden />
                {t("importer.drop.pick")}
              </Button>
            </>
          )}
        </div>

        <div className="flex items-center gap-4 text-sm font-semibold text-muted-foreground" aria-hidden>
          <span className="h-px flex-1 bg-border" />
          {t("importer.or")}
          <span className="h-px flex-1 bg-border" />
        </div>

        <div className="flex flex-col gap-2">
          <Label htmlFor={`${id}-url`}>
            <Link2 className="size-4 text-primary" aria-hidden />
            {t("importer.url.label")}
          </Label>
          <Input
            id={`${id}-url`}
            type="url"
            inputMode="url"
            autoComplete="off"
            spellCheck={false}
            placeholder={t("importer.url.placeholder")}
            value={url}
            onChange={(e) => onUrl(e.target.value)}
            aria-invalid={urlInvalid}
            aria-describedby={`${id}-url-note`}
            className="h-12 text-base"
          />
          <p id={`${id}-url-note`} className={cn("text-sm", urlInvalid ? "text-destructive" : "text-muted-foreground")}>
            {urlInvalid ? t("importer.url.invalid") : t("importer.url.note")}
          </p>
          <div className="flex items-start gap-3 pt-1">
            <input
              id={`${id}-subs`}
              type="checkbox"
              checked={useSubtitles}
              onChange={(e) => setUseSubtitles(e.target.checked)}
              aria-describedby={`${id}-subs-hint`}
              className="mt-1 size-4 shrink-0 accent-primary"
            />
            <div className="flex flex-col gap-1">
              <label htmlFor={`${id}-subs`} className="font-medium">
                {t("importer.subtitles.option")}
              </label>
              <p id={`${id}-subs-hint`} className="text-sm text-muted-foreground">
                {t("importer.subtitles.hint")}
              </p>
            </div>
          </div>
        </div>
      </section>

      <section className="flex flex-col gap-3">
        <Label id={`${id}-profile`}>{t("importer.profile")}</Label>
        <ToggleGroup
          type="single"
          value={profile}
          onValueChange={(v) => v && setProfile(v as ImportProfile)}
          aria-labelledby={`${id}-profile`}
        >
          {PROFILES.map((p) => (
            <ToggleGroupItem key={p} value={p} className="h-11 px-5">
              {t(`controls.profile.${p}`)}
            </ToggleGroupItem>
          ))}
        </ToggleGroup>
        <ModelList t={t} models={models} missing={missing} />
      </section>

      <div className="flex justify-end">
        <Button
          size="lg"
          disabled={!canStart}
          onClick={() => {
            if (source === null) return;
            setBusy(true);
            void start(source, { kind: profile }, { use_subtitles: useSubtitles }).finally(() => setBusy(false));
          }}
        >
          {busy && <LoaderCircle className="animate-spin" aria-hidden />}
          {t("importer.start")}
        </Button>
      </div>
    </div>
  );
}

function ModelList({ t, models, missing }: { t: T; models: ImportModel[] | null; missing: boolean }) {
  if (models === null) {
    return <div className="h-20 animate-pulse rounded-lg bg-surface" aria-hidden />;
  }
  return (
    <div className="flex flex-col gap-2 rounded-lg bg-surface px-4 py-3.5 text-sm">
      <p className="font-semibold">{t("importer.models.title")}</p>
      <ul className="flex flex-col gap-1.5">
        {models.map((m) => (
          <li key={`${m.purpose}-${m.model_id}`} className="flex items-start gap-2" title={m.problem ?? m.path}>
            {m.present ? (
              <Check className="mt-0.5 size-4 shrink-0 text-cleaned" aria-hidden />
            ) : (
              <X className={cn("mt-0.5 size-4 shrink-0", m.required ? "text-destructive" : "text-amber")} aria-hidden />
            )}
            <span>
              <span className="font-semibold">{m.name}</span>{" "}
              <span className="text-muted-foreground">
                · {t(`importer.purpose.${m.purpose}`)} ·{" "}
                {m.present
                  ? t("importer.model.present")
                  : m.required
                    ? t("importer.model.missing")
                    : t("importer.model.optional")}
              </span>
              {m.replaces !== undefined && (
                <span className="block text-muted-foreground">
                  {t("importer.model.replaces", { name: m.replaces })}
                </span>
              )}
            </span>
          </li>
        ))}
      </ul>
      {missing && <MissingModels t={t} />}
    </div>
  );
}

function MissingModels({ t }: { t: T }) {
  return (
    <div className="flex flex-col items-start gap-2 pt-1">
      <p className="text-destructive">{t("importer.models.missing")}</p>
      <Button variant="outline" asChild>
        <a href={hrefOf("models")} className="no-underline">
          <Download aria-hidden />
          {t("importer.models.download")}
        </a>
      </Button>
    </div>
  );
}

// --------------------------------------------------------------- running

const STEP_LABEL: Record<ImportStatus["steps"][number], MessageKey> = {
  tools: "importer.step.tools",
  subtitles: "importer.step.subtitles",
  video: "importer.step.video",
  extract: "importer.step.extract",
  models: "importer.step.models",
  transcribe: "importer.step.transcribe",
};

const STATE_LABEL: Record<StepState, MessageKey> = {
  done: "importer.state.done",
  active: "importer.state.active",
  pending: "importer.state.pending",
  stopped: "importer.state.stopped",
};

function StepList({ t, status }: { t: T; status: ImportStatus }) {
  return (
    <ol className="flex flex-col gap-1">
      {stepStates(status).map(({ step, state }) => (
        <li
          key={step}
          className={cn(
            "flex min-h-11 items-center gap-3 rounded-lg px-3",
            state === "active" && "bg-primary-soft",
            state === "pending" && "text-muted-foreground",
          )}
        >
          <span
            className={cn(
              "flex size-7 shrink-0 items-center justify-center rounded-full",
              state === "done" && "bg-cleaned-soft text-cleaned",
              state === "active" && "bg-primary text-primary-foreground",
              state === "pending" && "border-2 border-input",
              state === "stopped" && "bg-muted text-soft-foreground",
            )}
            aria-hidden
          >
            {state === "done" && <Check className="size-4" />}
            {state === "active" && <LoaderCircle className="size-4 animate-spin motion-reduce:animate-none" />}
            {state === "stopped" && <X className="size-4" />}
          </span>
          <span className={cn("font-semibold", state === "active" && "text-foreground")}>{t(STEP_LABEL[step])}</span>
          <span className="sr-only">: {t(STATE_LABEL[state])}</span>
          {state === "active" && status.fraction !== null && step !== "models" && (
            <span className="ml-auto font-bold text-primary tabular-nums">
              {t("importer.percent", { percent: Math.floor(status.fraction * 100) })}
            </span>
          )}
        </li>
      ))}
    </ol>
  );
}

function etaText(t: T, eta: number | null): string {
  const minutes = etaMinutes(eta);
  if (minutes === undefined) return t("importer.eta.unknown");
  return minutes === null ? t("importer.eta.soon") : t("importer.eta.minutes", { minutes });
}

function RunningView({
  t,
  state,
  status,
  onCancel,
}: {
  t: T;
  state: ImportState;
  status: ImportStatus;
  onCancel(): void;
}) {
  const segments = shownSegments(state);
  const transcribing = status.step === "transcribe";
  const percent = status.fraction === null ? null : Math.floor(status.fraction * 100);
  return (
    <div className="flex flex-col gap-8">
      <Card className="flex flex-col gap-6 px-5 py-6 sm:px-7">
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div className="min-w-0 space-y-1">
            <p className="text-sm font-semibold text-muted-foreground">{t("importer.running")}</p>
            <p className="truncate text-lg font-bold" title={status.title ?? undefined}>
              {status.title ?? sourceLabel(status)}
            </p>
          </div>
          <Button variant="outline" onClick={onCancel}>
            <X aria-hidden />
            {t("importer.cancel")}
          </Button>
        </div>

        <div className="flex flex-col gap-2" aria-live="polite">
          <Progress value={percent} aria-label={status.step ? t(STEP_LABEL[status.step]) : undefined} />
          <div className="flex flex-wrap justify-between gap-x-4 gap-y-1 text-sm text-soft-foreground">
            <span>
              {status.step ? t(STEP_LABEL[status.step]) : ""}
              {status.detail ? ` · ${status.detail}` : ""}
            </span>
            {transcribing && <span className="tabular-nums">{etaText(t, status.eta_s)}</span>}
          </div>
          {status.step === "tools" && <p className="text-sm text-muted-foreground">{t("importer.toolsOnce")}</p>}
        </div>

        <StepList t={t} status={status} />
        {status.notice && <Notice text={status.notice} />}
      </Card>

      {segments.length > 0 && (
        <section className="flex flex-col gap-3">
          <p className="text-sm font-semibold text-muted-foreground">
            {t("importer.segmentsSoFar", { count: segments.length })}
          </p>
          <SegmentList segments={segments.slice(-6)} />
        </section>
      )}
    </div>
  );
}

function sourceLabel(status: ImportStatus): string {
  const s = status.source;
  if (s === null) return "";
  return s.kind === "file" ? fileName(s.path) : s.url;
}

function Notice({ text }: { text: string }) {
  return (
    <p className="flex gap-2 rounded-lg bg-amber-soft px-3.5 py-3 text-sm leading-snug text-foreground">
      <CircleAlert className="mt-0.5 size-4 shrink-0 text-amber" aria-hidden />
      {text}
    </p>
  );
}

// ---------------------------------------------------------------- result

function SegmentList({ segments }: { segments: Segment[] }) {
  return (
    <ol className="flex flex-col gap-4">
      {segments.map((s) => (
        <li key={s.id} className="grid grid-cols-[3.75rem_1fr] gap-3 sm:grid-cols-[4.5rem_1fr]">
          <span className="pt-0.5 text-sm font-semibold text-muted-foreground tabular-nums">
            {formatClock(s.words[0]?.t0 ?? 0)}
          </span>
          <p className="text-[1.0625rem] leading-relaxed">{segmentText(s)}</p>
        </li>
      ))}
    </ol>
  );
}

function ResultView({
  t,
  state,
  status,
  onNew,
  demo,
}: {
  t: T;
  state: ImportState;
  status: ImportStatus;
  onNew(): void;
  demo: boolean;
}) {
  const transcript = state.transcript;
  const segments = shownSegments(state);
  const report = status.report;
  const duration = transcript?.duration ?? status.duration_s;
  const youtube = transcript?.source.kind === "url" || status.source?.kind === "url";

  const copy = () => {
    navigator.clipboard
      .writeText(transcriptText(segments))
      .then(() => toast.success(t("importer.copied")))
      .catch(() => toast.error(t("importer.copyError")));
  };

  const facts: string[] = [];
  if (duration !== null && duration !== undefined) {
    facts.push(t("importer.result.duration", { duration: formatClock(duration) }));
  }
  facts.push(t("importer.result.segments", { count: segments.length }));
  const provenance = transcript?.provenance ?? status.provenance ?? null;
  const textSource =
    provenance === null
      ? null
      : provenance.kind === "asr"
        ? t("importer.provenance.asr")
        : provenance.automatic
          ? t("importer.provenance.auto")
          : t("importer.provenance.author");
  const savedId = transcript?.id ?? status.job_id;

  return (
    <div className="flex flex-col gap-8">
      <Card className="flex flex-col gap-4 px-5 py-6 sm:px-7">
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div className="min-w-0 space-y-2">
            <Badge variant="cleaned">{youtube ? t("importer.source.youtube") : t("importer.source.file")}</Badge>
            <h2 className="text-xl font-bold break-words">{transcript?.title ?? status.title ?? sourceLabel(status)}</h2>
            <p className="text-sm text-soft-foreground">{facts.join(" · ")}</p>
            {textSource !== null && (
              <p className="text-sm font-semibold">{t("importer.result.textSource", { source: textSource })}</p>
            )}
          </div>
          <div className="flex flex-wrap gap-2">
            {!demo && savedId !== null && (
              <Button variant="outline" asChild>
                <a href={hrefOfTranscript(savedId)}>{t("importer.result.openSummary")}</a>
              </Button>
            )}
            <Button onClick={copy} disabled={segments.length === 0}>
              <Copy aria-hidden />
              {t("importer.copy")}
            </Button>
            <Button variant="outline" disabled>
              <Share aria-hidden />
              {t("importer.export")}
              <Badge variant="outline" className="ml-1">
                {t("importer.soon")}
              </Badge>
            </Button>
          </div>
        </div>
        {report && (
          <ul className="flex flex-col gap-1 text-sm text-muted-foreground">
            {report.rtf > 0 && (
              <li>
                {t("importer.result.speed", {
                  elapsed: formatClock(report.elapsed_s),
                  speed: Math.max(1, Math.round(1 / report.rtf)),
                })}
              </li>
            )}
            {report.redecoded > 0 && <li>{t("importer.result.redecoded", { count: report.redecoded })}</li>}
            {report.failed > 0 && (
              <li className="text-destructive">{t("importer.result.failed", { count: report.failed })}</li>
            )}
          </ul>
        )}
        {status.notice && <Notice text={status.notice} />}
      </Card>

      {transcript && transcript.chapters.length > 0 && (
        <section className="flex flex-col gap-3">
          <h2 className="text-lg font-bold">{t("importer.chapters")}</h2>
          <ol className="flex flex-col gap-1 rounded-lg bg-surface px-4 py-3">
            {transcript.chapters.map((c) => (
              <li key={`${c.t0}-${c.title}`} className="flex gap-3 py-1">
                <span className="w-14 shrink-0 text-sm font-semibold text-muted-foreground tabular-nums">
                  {formatClock(c.t0)}
                </span>
                <span>{c.title}</span>
              </li>
            ))}
          </ol>
        </section>
      )}

      <section className="flex flex-col gap-4">
        <h2 className="text-lg font-bold">{t("importer.transcript")}</h2>
        {segments.length === 0 ? (
          <p className="rounded-lg bg-surface px-4 py-4 text-soft-foreground">{t("importer.result.empty")}</p>
        ) : (
          <SegmentList segments={segments} />
        )}
      </section>

      <div className="flex justify-center">
        <Button variant="secondary" onClick={onNew}>
          <RotateCcw aria-hidden />
          {t("importer.new")}
        </Button>
      </div>
    </div>
  );
}

// ------------------------------------------------- cancelled / failed

function StoppedView({ t, status, onNew }: { t: T; status: ImportStatus; onNew(): void }) {
  const cancelled = status.phase === "cancelled";
  return (
    <Card className="flex flex-col items-start gap-5 px-5 py-6 sm:px-7">
      <div className="flex items-start gap-3">
        <span
          className={cn(
            "flex size-11 shrink-0 items-center justify-center rounded-full",
            cancelled ? "bg-muted text-soft-foreground" : "bg-recording-soft text-recording",
          )}
          aria-hidden
        >
          {cancelled ? <X className="size-5" /> : <CircleAlert className="size-5" />}
        </span>
        <div className="space-y-1" role={cancelled ? undefined : "alert"}>
          <h2 className="text-lg font-bold">
            {cancelled ? t("importer.cancelled.title") : t("importer.failed.title")}
          </h2>
          <p className="text-soft-foreground">{cancelled ? t("importer.cancelled.body") : status.error}</p>
        </div>
      </div>
      {status.steps.length > 0 && <StepList t={t} status={status} />}
      <div className="flex flex-wrap gap-2">
        {status.missing_models && (
          <Button asChild>
            <a href={hrefOf("models")} className="no-underline">
              <Download aria-hidden />
              {t("importer.models.download")}
            </a>
          </Button>
        )}
        <Button variant={status.missing_models ? "outline" : "default"} onClick={onNew}>
          <RotateCcw aria-hidden />
          {t("importer.new")}
        </Button>
      </div>
    </Card>
  );
}
