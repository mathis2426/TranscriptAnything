// « Une réunion » (route #meeting): records a video call on two tracks (your
// microphone, the sound of the computer), then transcribes them on this
// computer and opens the Compte rendu (Rust: src-tauri/src/meeting).
// UI v2 (docs/design/maquette-v2/Reunion.dc.html): no live text in v1, the
// recording view shows the status pill, the time and both input levels.

import { Check, CircleAlert, Download, LoaderCircle, Mic, Pause, Play, RotateCcw, Users, X } from "lucide-react";
import { useCallback, useEffect, useId, useState } from "react";
import { toast } from "sonner";
import { MicPicker } from "@/components/DictationSettings";
import { Button } from "@/components/ui/button";
import { Badge, Card, Input, Label } from "@/components/ui/misc";
import { Progress } from "@/components/ui/progress";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import type { MessageKey } from "@/i18n/messages";
import { etaMinutes } from "@/lib/importJob";
import { type MicChoice, type MicrophoneInfo, levelFraction } from "@/lib/liveSession";
import {
  type MeetingStatus,
  type MeetingStep,
  type StepState,
  type TrackLevel,
  defaultMeetingTitle,
  formatElapsed,
  isRecording,
  meetingApi,
  meetingSteps,
  peakDb,
} from "@/lib/meeting";
import { usePreferences, useT } from "@/lib/preferences";
import { hrefOf, hrefOfTranscriptAt } from "@/lib/routes";
import { useMeeting } from "@/lib/useMeeting";
import { cn } from "@/lib/utils";
import type { LanguageProfile } from "@/types/core";
import { ScreenFrame, ScreenHeader } from "./EmptyState";

type T = ReturnType<typeof useT>;

const PROFILES = ["fr_en_mixed", "french", "english"] as const;
type MeetingProfile = (typeof PROFILES)[number];

function asMeetingProfile(profile: LanguageProfile): MeetingProfile {
  return profile.kind === "other" ? "fr_en_mixed" : profile.kind;
}

/** Transcripts already opened from this screen (not opened again on return). */
const opened = new Set<string>();

export function MeetingScreen() {
  const t = useT();
  const onError = useCallback((message: string) => toast.error(message), []);
  const api = useMeeting(onError);
  const status = api.status;
  // « Nouvelle réunion » after a finished/failed one: back to the form.
  const [dismissed, setDismissed] = useState(false);
  const phase = status?.phase ?? "idle";

  const finishedId = phase === "finished" ? (status?.transcript_id ?? null) : null;
  useEffect(() => {
    if (finishedId === null || api.demo || opened.has(finishedId)) return;
    opened.add(finishedId);
    window.location.hash = hrefOfTranscriptAt(finishedId, { tab: "summary" });
  }, [finishedId, api.demo]);

  const ended = phase === "finished" || phase === "failed" || phase === "cancelled";
  const showForm = phase === "idle" || (dismissed && ended);

  return (
    <ScreenFrame>
      <ScreenHeader
        title={t("meeting.title")}
        subtitle={showForm ? t("meeting.subtitle") : undefined}
        back="home"
        badge={api.demo ? <Badge variant="preview">{t("meeting.demo")}</Badge> : undefined}
      />
      {status === null ? (
        <LoaderCircle className="mx-auto size-6 animate-spin text-muted-foreground" aria-hidden />
      ) : showForm ? (
        <MeetingForm
          t={t}
          status={status}
          start={async (r) => {
            const ok = await api.start(r);
            if (ok) setDismissed(false);
          }}
        />
      ) : isRecording(status) ? (
        <RecordingView
          t={t}
          status={status}
          onPause={() => void api.pause()}
          onResume={() => void api.resume()}
          onStop={() => void api.stop()}
        />
      ) : phase === "transcribing" ? (
        <TranscribingView t={t} status={status} onCancel={() => void api.cancel()} />
      ) : phase === "finished" ? (
        <DoneView t={t} status={status} demo={api.demo} onNew={() => setDismissed(true)} />
      ) : (
        <StoppedView t={t} status={status} onRetry={() => void api.retry()} onNew={() => setDismissed(true)} />
      )}
    </ScreenFrame>
  );
}

// ------------------------------------------------------------------ form

function MeetingForm({
  t,
  status,
  start,
}: {
  t: T;
  status: MeetingStatus;
  start(request: { title: string | null; profile: LanguageProfile; mic: MicChoice | null }): Promise<void>;
}) {
  const id = useId();
  const { locale } = usePreferences();
  const [title, setTitle] = useState(() => defaultMeetingTitle(new Date(), locale === "en" ? "en" : "fr"));
  const [profile, setProfile] = useState<MeetingProfile>(asMeetingProfile(status.profile));
  const [mic, setMic] = useState<MicChoice | null>(null);
  const [microphones, setMicrophones] = useState<MicrophoneInfo[] | null>(null);
  const [busy, setBusy] = useState(false);

  const loadMicrophones = useCallback(() => {
    meetingApi
      .microphones()
      .then(setMicrophones)
      .catch(() => setMicrophones([]));
  }, []);
  useEffect(loadMicrophones, [loadMicrophones]);

  return (
    <div className="flex flex-col gap-8">
      <Card className="flex flex-col gap-6 px-5 py-6 sm:px-7">
        <div className="flex flex-col gap-2">
          <Label htmlFor={`${id}-title`}>{t("meeting.form.title")}</Label>
          <Input id={`${id}-title`} value={title} onChange={(e) => setTitle(e.target.value)} className="h-11" />
        </div>
        <MicPicker
          microphones={microphones}
          value={mic}
          notice={null}
          disabled={busy}
          onChange={setMic}
          onRefresh={loadMicrophones}
          handsFreeText={t("meeting.handsFree")}
        />
        <div className="flex flex-col gap-3">
          <Label id={`${id}-profile`}>{t("meeting.form.profile")}</Label>
          <ToggleGroup
            type="single"
            value={profile}
            onValueChange={(v) => v && setProfile(v as MeetingProfile)}
            aria-labelledby={`${id}-profile`}
          >
            {PROFILES.map((p) => (
              <ToggleGroupItem key={p} value={p} className="h-11 px-5">
                {t(`controls.profile.${p}`)}
              </ToggleGroupItem>
            ))}
          </ToggleGroup>
        </div>
        <ul className="flex flex-col gap-2 rounded-lg bg-surface px-4 py-3.5 text-sm text-soft-foreground">
          <li>{t("meeting.form.tip")}</li>
          <li>{t("meeting.form.consent")}</li>
        </ul>
      </Card>
      <div className="flex justify-end">
        <Button
          size="lg"
          disabled={busy}
          onClick={() => {
            setBusy(true);
            void start({ title: title.trim() || null, profile: { kind: profile }, mic }).finally(() =>
              setBusy(false),
            );
          }}
        >
          {busy ? <LoaderCircle className="animate-spin" aria-hidden /> : <Users aria-hidden />}
          {t("meeting.record")}
        </Button>
      </div>
    </div>
  );
}

// ------------------------------------------------------------- recording

function TrackMeter({
  label,
  device,
  level,
  off,
  icon: Icon,
}: {
  label: string;
  device: string | null;
  level: TrackLevel;
  off: string | null;
  icon: typeof Mic;
}) {
  const t = useT();
  return (
    <div className="flex flex-col gap-2 rounded-xl bg-surface px-4 py-3.5">
      <div className="flex items-center gap-2 text-sm">
        <Icon className="size-4 shrink-0 text-soft-foreground" aria-hidden />
        <span className="font-semibold">{label}</span>
        <span className="min-w-0 truncate text-muted-foreground">· {off ?? device ?? ""}</span>
      </div>
      <div
        className="relative h-2 overflow-hidden rounded-full bg-muted"
        role="meter"
        aria-label={t("meeting.track.level", { name: label })}
        aria-valuemin={-60}
        aria-valuemax={0}
        aria-valuenow={Math.round(Math.max(-60, level.rms_dbfs))}
      >
        {off === null && (
          <>
            <div
              className="h-full rounded-full bg-cleaned transition-[width] duration-200"
              style={{ width: `${levelFraction(level.rms_dbfs) * 100}%` }}
            />
            <div
              className="absolute top-0 h-full w-0.5 bg-foreground/50"
              style={{ left: `${levelFraction(peakDb(level.peak)) * 100}%` }}
            />
          </>
        )}
      </div>
    </div>
  );
}

function Notices({ status }: { status: MeetingStatus }) {
  if (!status.notice) return null;
  return (
    <div className="flex flex-col gap-2">
      {status.notice.split("\n").map((line) => (
        <p key={line} className="flex gap-2 rounded-lg bg-amber-soft px-3.5 py-3 text-sm leading-snug text-foreground">
          <CircleAlert className="mt-0.5 size-4 shrink-0 text-amber" aria-hidden />
          {line}
        </p>
      ))}
    </div>
  );
}

function RecordingView({
  t,
  status,
  onPause,
  onResume,
  onStop,
}: {
  t: T;
  status: MeetingStatus;
  onPause(): void;
  onResume(): void;
  onStop(): void;
}) {
  const paused = status.phase === "paused";
  return (
    <div className="flex flex-col gap-8">
      <section className="flex flex-col gap-8 rounded-2xl border px-4 pt-5 pb-7 sm:px-8">
        <div className="flex flex-wrap items-center gap-3">
          <span className="min-w-0 basis-full truncate font-semibold text-soft-foreground sm:basis-auto">
            {status.title}
          </span>
          <span
            className={cn(
              "flex items-center gap-2.5 rounded-full px-4 py-2 font-bold tabular-nums",
              paused ? "bg-amber-soft text-amber" : "bg-recording-soft text-recording",
            )}
            role="timer"
            aria-live="off"
          >
            <span
              className={cn(
                "size-2.5 rounded-full",
                paused ? "bg-amber" : "animate-pulse bg-recording motion-reduce:animate-none",
              )}
              aria-hidden
            />
            {t(paused ? "meeting.state.paused" : "meeting.state.recording")} · {formatElapsed(status.elapsed_s)}
          </span>
          <span className="flex-1" />
          <Button
            variant="secondary"
            size="icon"
            onClick={paused ? onResume : onPause}
            aria-label={t(paused ? "meeting.resume" : "meeting.pause")}
            title={t(paused ? "meeting.resume" : "meeting.pause")}
          >
            {paused ? <Play className="fill-current" aria-hidden /> : <Pause className="fill-current" aria-hidden />}
          </Button>
          <Button onClick={onStop}>{t("meeting.finish")}</Button>
        </div>

        <div className="grid gap-3 sm:grid-cols-2">
          <TrackMeter
            icon={Mic}
            label={t("meeting.track.mic")}
            device={status.mic_name}
            level={status.mic}
            off={null}
          />
          <TrackMeter
            icon={Users}
            label={t("meeting.track.system")}
            device={status.system_name}
            level={status.system}
            off={status.system_name === null ? t("meeting.track.none") : null}
          />
        </div>
        <p className="text-center text-sm text-muted-foreground">
          {paused ? t("meeting.paused.hint") : t("meeting.recording.hint")}
        </p>
      </section>
      {status.hands_free && (
        <p className="flex gap-2 rounded-lg bg-amber-soft px-3.5 py-3 text-sm leading-snug" role="note">
          <CircleAlert className="mt-0.5 size-4 shrink-0 text-amber" aria-hidden />
          {t("meeting.handsFree")}
        </p>
      )}
      <Notices status={status} />
    </div>
  );
}

// ---------------------------------------------------------- transcription

const STEP_LABEL: Record<MeetingStep, MessageKey> = {
  models: "meeting.step.models",
  transcribe_mic: "meeting.step.transcribe_mic",
  transcribe_system: "meeting.step.transcribe_system",
  save: "meeting.step.save",
};

function StepList({ t, status }: { t: T; status: MeetingStatus }) {
  return (
    <ol className="flex flex-col gap-1">
      {meetingSteps(status).map(({ step, state }: { step: MeetingStep; state: StepState }) => (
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
          <span className="font-semibold">{t(STEP_LABEL[step])}</span>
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

function TranscribingView({ t, status, onCancel }: { t: T; status: MeetingStatus; onCancel(): void }) {
  const percent = status.fraction === null ? null : Math.floor(status.fraction * 100);
  return (
    <Card className="flex flex-col gap-6 px-5 py-6 sm:px-7">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-1">
          <p className="text-sm font-semibold text-muted-foreground">{t("meeting.transcribing")}</p>
          <p className="truncate text-lg font-bold">
            {status.title} · {formatElapsed(status.elapsed_s)}
          </p>
        </div>
        <Button variant="outline" onClick={onCancel}>
          <X aria-hidden />
          {t("meeting.cancel")}
        </Button>
      </div>
      <div className="flex flex-col gap-2" aria-live="polite">
        <Progress value={percent} aria-label={status.step ? t(STEP_LABEL[status.step]) : undefined} />
        <div className="flex flex-wrap justify-between gap-x-4 gap-y-1 text-sm text-soft-foreground">
          <span>{status.step ? t(STEP_LABEL[status.step]) : ""}</span>
          {percent !== null && <span className="tabular-nums">{etaText(t, status.eta_s)}</span>}
        </div>
      </div>
      <StepList t={t} status={status} />
      <Notices status={status} />
    </Card>
  );
}

// ------------------------------------------------------------------ end

function Folder({ t, status }: { t: T; status: MeetingStatus }) {
  if (!status.recording_dir) return null;
  return (
    <p className="text-xs break-all text-muted-foreground">{t("meeting.folder", { path: status.recording_dir })}</p>
  );
}

function DoneView({ t, status, demo, onNew }: { t: T; status: MeetingStatus; demo: boolean; onNew(): void }) {
  const href = status.transcript_id && !demo ? hrefOfTranscriptAt(status.transcript_id, { tab: "summary" }) : hrefOf("summary");
  return (
    <Card className="flex flex-col items-start gap-5 px-5 py-6 sm:px-7">
      <div className="flex items-start gap-3">
        <span
          className="flex size-11 shrink-0 items-center justify-center rounded-full bg-cleaned-soft text-cleaned"
          aria-hidden
        >
          <Check className="size-5" />
        </span>
        <div className="space-y-1">
          <h2 className="text-lg font-bold">{t("meeting.done.title")}</h2>
          <p className="text-soft-foreground">{t("meeting.done.body", { count: status.segments })}</p>
        </div>
      </div>
      <Notices status={status} />
      <div className="flex flex-wrap gap-2">
        <Button asChild>
          <a href={href} className="no-underline">
            {t("meeting.done.open")}
          </a>
        </Button>
        <Button variant="outline" onClick={onNew}>
          <Users aria-hidden />
          {t("meeting.new")}
        </Button>
      </div>
      <Folder t={t} status={status} />
    </Card>
  );
}

function StoppedView({
  t,
  status,
  onRetry,
  onNew,
}: {
  t: T;
  status: MeetingStatus;
  onRetry(): void;
  onNew(): void;
}) {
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
          <h2 className="text-lg font-bold">{t(cancelled ? "meeting.cancelled.title" : "meeting.failed.title")}</h2>
          <p className="whitespace-pre-line text-soft-foreground">
            {cancelled ? t("meeting.cancelled.body") : status.error}
          </p>
        </div>
      </div>
      {status.step !== null && <StepList t={t} status={status} />}
      <div className="flex flex-wrap gap-2">
        {status.missing_models && (
          <Button asChild>
            <a href={hrefOf("models")} className="no-underline">
              <Download aria-hidden />
              {t("importer.models.download")}
            </a>
          </Button>
        )}
        {status.can_retry && (
          <Button variant={status.missing_models ? "outline" : "default"} onClick={onRetry}>
            <RotateCcw aria-hidden />
            {t("meeting.retry")}
          </Button>
        )}
        <Button variant="outline" onClick={onNew}>
          <Users aria-hidden />
          {t("meeting.new")}
        </Button>
      </div>
      <Folder t={t} status={status} />
    </Card>
  );
}
