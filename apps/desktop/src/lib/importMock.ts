// Browser preview of « Un fichier ou une vidéo » (no Tauri): a simulated
// job that goes through the same steps and events as the real one, with an
// example transcript. Nothing is downloaded or transcribed.

import type { JobEvent, LanguageProfile, Segment, Transcript } from "@/types/core";
import {
  DEFAULT_IMPORT_OPTIONS,
  type ImportModel,
  type ImportOptions,
  type ImportSource,
  type ImportStatus,
  type ImportStep,
  fileName,
  idleStatus,
} from "./importJob";
import type { ImportBackend, ImportHandlers } from "./useImportJob";

const EXAMPLE: [number, string][] = [
  [0.4, "Bonjour à tous et bienvenue dans cette nouvelle vidéo."],
  [4.1, "Aujourd'hui on parle de la préparation d'une réunion efficace, en trois étapes."],
  [9.8, "Première étape : un ordre du jour clair, envoyé la veille à tous les participants."],
  [16.2, "Deuxième étape : on fixe la durée, et on s'y tient, même si la discussion est passionnante."],
  [23.5, "Troisième étape : on termine par les décisions et les actions, avec un responsable pour chacune."],
  [31.0, "Le compte rendu part dans l'heure, sinon personne ne le lit."],
  [36.4, "C'est tout pour aujourd'hui, merci de m'avoir écouté et à la semaine prochaine."],
];

const DURATION = 42;

function segment(id: number, t0: number, text: string, t1: number): Segment {
  const tokens = text.split(" ");
  const step = (t1 - t0) / tokens.length;
  return {
    id,
    rev: 1,
    state: "final",
    track: "file",
    speaker: null,
    stable_len: tokens.length,
    words: tokens.map((w, i) => ({
      text: w,
      t0: t0 + i * step,
      t1: t0 + (i + 1) * step,
      confidence: 0.97,
      lang: "fr",
    })),
    edits: [],
  };
}

function exampleSegments(): Segment[] {
  return EXAMPLE.map(([t0, text], i) => segment(i + 1, t0, text, EXAMPLE[i + 1]?.[0] ?? DURATION - 1));
}

const TICK_MS = 150;

/** Step lengths of the simulation, in ticks. */
const TICKS: Record<ImportStep, number> = {
  tools: 10,
  subtitles: 6,
  video: 10, extract: 5, models: 5, transcribe: 40 };

export function createMockImportBackend(): ImportBackend {
  let status: ImportStatus = idleStatus({ kind: "fr_en_mixed" });
  let transcript: Transcript | null = null;
  let toolsInstalled = false;
  let timer: ReturnType<typeof setInterval> | null = null;
  const listeners = new Set<ImportHandlers>();
  let jobCount = 0;

  const emit = (next: ImportStatus) => {
    status = next;
    listeners.forEach((h) => h.status(status));
  };
  const event = (e: JobEvent) => listeners.forEach((h) => h.jobEvent(e));

  const stop = () => {
    if (timer !== null) clearInterval(timer);
    timer = null;
  };

  const run = (jobId: string, steps: ImportStep[], title: string, source: ImportSource, subtitles: boolean) => {
    const segments = exampleSegments();
    let index = 0;
    let tick = 0;
    let sent = 0;
    timer = setInterval(() => {
      const step = steps[index];
      if (step === undefined) return;
      tick += 1;
      const fraction = Math.min(1, tick / TICKS[step]);
      const next: ImportStatus = { ...status, step, fraction, detail: null };
      if (step === "tools") next.detail = fraction < 0.5 ? "ffmpeg" : "yt-dlp";
      if (step === "models") next.detail = "Qwen3-ASR 0.6B";
      if (step === "subtitles") {
        next.title = title;
        next.detail = fraction < 0.3 ? null : "Sous-titres automatiques de YouTube (fr)";
      }
      if (step === "video" || step === "extract") next.title = title;
      if (step === "transcribe") {
        next.duration_s = DURATION;
        next.eta_s = fraction > 0.05 ? ((1 - fraction) / fraction) * tick * 4 : null;
        while (sent < segments.length && (sent + 1) / segments.length <= fraction) {
          const s = segments[sent];
          sent += 1;
          if (s) event({ type: "segment_updated", job_id: jobId, segment: s });
        }
        next.segments = sent;
        event({ type: "progress", job_id: jobId, stage: "transcribing", fraction });
      }
      emit(next);
      if (fraction < 1) return;
      index += 1;
      tick = 0;
      if (index < steps.length) return;
      stop();
      toolsInstalled = true;
      transcript = {
        id: jobId,
        title,
        source: source.kind === "url" ? { kind: "url", url: source.url } : { kind: "file", path: source.path },
        created_at: new Date().toISOString(),
        duration: DURATION,
        profile: status.profile,
        speakers: [],
        segments,
        chapters:
          source.kind === "url"
            ? [
                { title: "Introduction", t0: 0, t1: 9.8 },
                { title: "Les trois étapes", t0: 9.8, t1: 31 },
                { title: "Conclusion", t0: 31, t1: DURATION },
              ]
            : [],
        summary: null,
        provenance: subtitles
          ? { kind: "subtitles", engine: "youtube-subtitles", automatic: true, lang: "fr" }
          : { kind: "asr", model: "qwen3-asr-0.6b" },
      };
      const done = transcript;
      listeners.forEach((h) => h.finished(done));
      emit({
        ...status,
        phase: "finished",
        step: null,
        fraction: 1,
        eta_s: null,
        detail: null,
        segments: segments.length,
        provenance: done.provenance ?? null,
        report: subtitles
          ? null
          : {
          audio_s: DURATION,
          elapsed_s: 9.4,
          rtf: 9.4 / DURATION,
          segments: segments.length,
          redecoded: 0,
          failed: 0,
          engine: "qwen3-asr-0.6b",
          fallback: null,
            },
      });
    }, TICK_MS);
  };

  return {
    demo: true,
    status: () => Promise.resolve(status),
    result: () => Promise.resolve(transcript),
    start: (source, profile: LanguageProfile, options: ImportOptions = DEFAULT_IMPORT_OPTIONS) => {
      if (status.phase === "running") return Promise.reject(new Error("Une transcription est déjà en cours."));
      jobCount += 1;
      const jobId = `demo-${jobCount}`;
      const url = source.kind === "url";
      // The demo video has automatic captions.
      const subtitles = url && options.use_subtitles;
      const steps: ImportStep[] = subtitles
        ? [...(toolsInstalled ? [] : (["tools"] as ImportStep[])), "subtitles"]
        : [
        ...(toolsInstalled ? [] : (["tools"] as ImportStep[])),
        ...(url ? (["video"] as ImportStep[]) : []),
        "extract",
        "models",
        "transcribe",
      ];
      const title = url ? "Préparer une réunion efficace (exemple)" : fileName(source.path).replace(/\.[^.]+$/, "");
      transcript = null;
      emit({
        ...idleStatus(profile),
        job_id: jobId,
        phase: "running",
        source,
        steps,
        step: steps[0] ?? null,
        fraction: 0,
        title: url ? null : title,
      });
      run(jobId, steps, title, source, subtitles);
      return Promise.resolve(status);
    },
    cancel: () => {
      if (status.phase === "running") {
        stop();
        emit({ ...status, phase: "cancelled", eta_s: null });
      }
      return Promise.resolve(status);
    },
    models: (profile) => {
      const mixed = profile.kind === "fr_en_mixed";
      const m = (model_id: string, name: string, purpose: ImportModel["purpose"]): ImportModel => ({
        model_id,
        name,
        present: true,
        path: `models/${model_id}`,
        problem: null,
        purpose,
        required: purpose !== "guard",
      });
      return Promise.resolve([
        m("silero-vad-v6", "Silero VAD v6", "vad"),
        mixed
          ? m("qwen3-asr-0.6b", "Qwen3-ASR 0.6B", "transcription")
          : m("parakeet-tdt-0.6b-v3", "Parakeet TDT v3", "transcription"),
        ...(mixed ? [] : [m("qwen3-asr-0.6b", "Qwen3-ASR 0.6B", "guard")]),
      ]);
    },
    pickFile: () => Promise.resolve("C:\\Users\\Vous\\Vidéos\\Réunion d'équipe.mp4"),
    subscribe: (h) => {
      listeners.add(h);
      return () => listeners.delete(h);
    },
  };
}
