// Replays a scenario of `JobEvent`s with a rhythm derived from the live
// latency parameters, to demo the live view without any engine.

import type { CleaningMode, JobEvent, LiveParams } from "@/types/core";
import { isJobEvent } from "@/types/core";

/** What happens before a step; its duration comes from `LiveParams`. */
export type StepDelay =
  /** The speaker starts a new utterance. */
  | "speech"
  /** A new pass-1 chunk was decoded. */
  | "chunk"
  /** End of utterance detected, pass 2 produced the final verbatim. */
  | "finalization"
  /** The cleaning pass returned its edits. */
  | "cleaning"
  /** The segment is sealed (no more visual revisions). */
  | "seal";

export interface ScenarioStep {
  after: StepDelay;
  event: JobEvent;
}

export interface Scenario {
  title: string;
  description?: string;
  steps: ScenarioStep[];
}

const STEP_DELAYS: readonly StepDelay[] = ["speech", "chunk", "finalization", "cleaning", "seal"];

export function parseScenario(json: unknown): Scenario {
  if (typeof json !== "object" || json === null) throw new Error("scenario: not an object");
  const { title, description, steps } = json as Record<string, unknown>;
  if (typeof title !== "string" || !Array.isArray(steps)) {
    throw new Error("scenario: missing title or steps");
  }
  const parsed = steps.map((s, i): ScenarioStep => {
    const { after, event } = (s ?? {}) as Record<string, unknown>;
    if (!STEP_DELAYS.includes(after as StepDelay) || !isJobEvent(event)) {
      throw new Error(`scenario: invalid step ${i}`);
    }
    return { after: after as StepDelay, event };
  });
  return {
    title,
    description: typeof description === "string" ? description : undefined,
    steps: parsed,
  };
}

/** Typical latency of the cleaning pass for each mode (demo values). */
const CLEANING_MS: Record<CleaningMode, number> = {
  rules_live_llm_at_end: 150,
  llm_per_sentence: 700,
  llm_two_sentences: 1300,
};

const SPEECH_GAP_MS = 900;
const SEAL_MS = 1200;

/** Delay, in ms, before a step is emitted. */
export function stepDelayMs(after: StepDelay, params: LiveParams): number {
  switch (after) {
    case "speech":
      return SPEECH_GAP_MS;
    case "chunk":
      return params.chunk_ms;
    case "finalization":
      // Pass 2 runs once the end-of-utterance silence has been observed.
      return Math.max(params.end_silence_ms, params.target_finalization_ms);
    case "cleaning":
      return CLEANING_MS[params.cleaning];
    case "seal":
      return SEAL_MS;
  }
}

/** Absolute emission time (ms from start) of every step. */
export function scheduleTimes(steps: readonly ScenarioStep[], params: LiveParams): number[] {
  let t = 0;
  return steps.map((s, i) => {
    // The first utterance starts right away.
    t += i === 0 ? 0 : stepDelayMs(s.after, params);
    return t;
  });
}

export interface Playback {
  cancel(): void;
  done: Promise<void>;
}

/** Emits the steps on a timer. `speed` > 1 plays faster. */
export function playScenario(
  scenario: Scenario,
  params: LiveParams,
  onEvent: (event: JobEvent) => void,
  speed = 1,
): Playback {
  const times = scheduleTimes(scenario.steps, params);
  const timers: ReturnType<typeof setTimeout>[] = [];
  let resolve!: () => void;
  const done = new Promise<void>((r) => (resolve = r));
  scenario.steps.forEach((step, i) => {
    timers.push(
      setTimeout(() => {
        onEvent(step.event);
        if (i === scenario.steps.length - 1) resolve();
      }, times[i]! / speed),
    );
  });
  if (scenario.steps.length === 0) resolve();
  return {
    cancel() {
      timers.forEach(clearTimeout);
      resolve();
    },
    done,
  };
}
