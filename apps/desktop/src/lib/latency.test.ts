import { describe, expect, it } from "vitest";
import fixtures from "@/fixtures/core.json";
import { PRESET_SLIDER_VALUE, type LiveParams } from "@/types/core";
import { liveParamsFallback, nearestPreset } from "./latency";

describe("liveParamsFallback mirrors LiveParams::from_slider", () => {
  it.each(fixtures.live_params_by_slider)("slider $slider", ({ slider, params }) => {
    expect(liveParamsFallback(slider)).toEqual(params as LiveParams);
  });

  it("clamps and handles NaN like Rust", () => {
    expect(liveParamsFallback(-3)).toEqual(liveParamsFallback(0));
    expect(liveParamsFallback(7)).toEqual(liveParamsFallback(1));
    expect(liveParamsFallback(Number.NaN)).toEqual(liveParamsFallback(0.5));
  });

  it("is monotonic and chunk-aligned", () => {
    let prev = liveParamsFallback(0);
    for (let i = 1; i <= 20; i++) {
      const p = liveParamsFallback(i / 20);
      expect(p.chunk_ms % 80).toBe(0);
      expect(p.chunk_ms).toBeGreaterThanOrEqual(prev.chunk_ms);
      expect(p.end_silence_ms).toBeGreaterThanOrEqual(prev.end_silence_ms);
      expect(p.target_finalization_ms).toBeGreaterThanOrEqual(prev.target_finalization_ms);
      prev = p;
    }
  });

  it("presets sit on the notches", () => {
    expect(nearestPreset(PRESET_SLIDER_VALUE.instant)).toBe("instant");
    expect(nearestPreset(PRESET_SLIDER_VALUE.balanced)).toBe("balanced");
    expect(nearestPreset(PRESET_SLIDER_VALUE.accurate)).toBe("accurate");
  });
});
