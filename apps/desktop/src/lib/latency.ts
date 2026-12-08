// Live latency parameters. The source of truth is Rust (`LiveParams::from_slider`,
// Tauri command `live_params`); `liveParamsFallback` mirrors it so the UI also
// works outside Tauri (`vite dev` in a browser). Fixture-tested against Rust.

import { invoke, isTauri } from "@tauri-apps/api/core";
import type { LatencyPreset, LiveParams } from "@/types/core";
import { PRESET_SLIDER_VALUE } from "@/types/core";

const INSTANT: LiveParams = {
  chunk_ms: 160,
  end_silence_ms: 300,
  max_utterance_s: 8,
  show_unstable_tail: true,
  cleaning: "rules_live_llm_at_end",
  target_ttft_ms: 300,
  target_finalization_ms: 600,
};
const BALANCED: LiveParams = {
  chunk_ms: 560,
  end_silence_ms: 550,
  max_utterance_s: 15,
  show_unstable_tail: true,
  cleaning: "llm_per_sentence",
  target_ttft_ms: 800,
  target_finalization_ms: 1500,
};
const ACCURATE: LiveParams = {
  chunk_ms: 1120,
  end_silence_ms: 900,
  max_utterance_s: 25,
  show_unstable_tail: false,
  cleaning: "llm_two_sentences",
  target_ttft_ms: 1500,
  target_finalization_ms: 3500,
};

const CHUNK_STEP_MS = 80;

const f32 = Math.fround;
const lerp = (a: number, b: number, t: number) => f32(a + f32(f32(b - a) * t));
const lerpInt = (a: number, b: number, t: number) => Math.round(lerp(a, b, t));

/** TypeScript mirror of `LiveParams::from_slider` (used outside Tauri). */
export function liveParamsFallback(value: number): LiveParams {
  const v = Number.isNaN(value) ? 0.5 : Math.min(1, Math.max(0, f32(value)));
  const [a, b, t] =
    v <= 0.5 ? [INSTANT, BALANCED, f32(v * 2)] : [BALANCED, ACCURATE, f32(f32(v - 0.5) * 2)];
  const chunk = lerpInt(a.chunk_ms, b.chunk_ms, t);
  const firstHalf = t < 0.5;
  return {
    chunk_ms:
      Math.max(1, Math.floor((chunk + CHUNK_STEP_MS / 2) / CHUNK_STEP_MS)) * CHUNK_STEP_MS,
    end_silence_ms: lerpInt(a.end_silence_ms, b.end_silence_ms, t),
    // Rust computes in f32; round to f32's shortest decimal for display.
    max_utterance_s: Number(lerp(a.max_utterance_s, b.max_utterance_s, t).toPrecision(7)),
    show_unstable_tail: firstHalf ? a.show_unstable_tail : b.show_unstable_tail,
    cleaning: firstHalf ? a.cleaning : b.cleaning,
    target_ttft_ms: lerpInt(a.target_ttft_ms, b.target_ttft_ms, t),
    target_finalization_ms: lerpInt(a.target_finalization_ms, b.target_finalization_ms, t),
  };
}

/** Live parameters from Rust when running in Tauri, from the mirror otherwise. */
export async function fetchLiveParams(slider: number): Promise<LiveParams> {
  if (isTauri()) {
    try {
      return await invoke<LiveParams>("live_params", { slider });
    } catch (err) {
      console.warn("live_params command failed, using the TS mirror", err);
    }
  }
  return liveParamsFallback(slider);
}

/** Nearest preset notch for a slider position. */
export function nearestPreset(slider: number): LatencyPreset {
  if (slider < 0.25) return "instant";
  if (slider <= 0.75) return "balanced";
  return "accurate";
}

export { PRESET_SLIDER_VALUE };
