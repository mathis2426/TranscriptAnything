import { describe, expect, it, vi } from "vitest";
import scenarioJson from "@/scenarios/dictation-demo.json";
import type { JobEvent } from "@/types/core";
import { applyEdits } from "./edits";
import { emptyLiveState, liveReducer, orderedSegments } from "./liveStore";
import { liveParamsFallback } from "./latency";
import { parseScenario, playScenario, scheduleTimes } from "./simulator";

const scenario = parseScenario(scenarioJson);

describe("demo scenario", () => {
  it("parses as JobEvents", () => {
    expect(scenario.steps.length).toBeGreaterThan(10);
  });

  it("ends with the expected cleaned texts", () => {
    let state = emptyLiveState;
    for (const { event } of scenario.steps) state = liveReducer(state, { type: "event", event });
    const clean = orderedSegments(state).map((s) => applyEdits(s.words, s.edits));
    expect(clean).toEqual([
      "On doit push la feature avant la deadline.",
      "Rendez-vous mardi à dix heures.",
      "Je pense qu'on peut merger la PR ce soir.",
    ]);
    // The scenario contains one late (stale) revision, which must be dropped.
    expect(state.staleDropped).toBe(1);
  });

  it("goes through every segment state", () => {
    const states = new Set(
      scenario.steps.flatMap(({ event }) => (event.type === "segment_updated" ? [event.segment.state] : [])),
    );
    expect([...states].sort()).toEqual(["cleaned", "final", "provisional", "sealed"]);
  });
});

describe("rhythm", () => {
  it("is faster with Instant than with Accurate", () => {
    const fast = scheduleTimes(scenario.steps, liveParamsFallback(0));
    const slow = scheduleTimes(scenario.steps, liveParamsFallback(1));
    expect(fast[0]).toBe(0);
    expect(fast.at(-1)!).toBeLessThan(slow.at(-1)!);
    // Non-decreasing times.
    fast.forEach((t, i) => i > 0 && expect(t).toBeGreaterThanOrEqual(fast[i - 1]!));
  });

  it("plays and can be cancelled", async () => {
    vi.useFakeTimers();
    const seen: JobEvent[] = [];
    const playback = playScenario(scenario, liveParamsFallback(0.5), (e) => seen.push(e));
    vi.advanceTimersByTime(1);
    expect(seen).toHaveLength(1);
    playback.cancel();
    vi.runAllTimers();
    expect(seen).toHaveLength(1);
    await playback.done;
    vi.useRealTimers();
  });
});
