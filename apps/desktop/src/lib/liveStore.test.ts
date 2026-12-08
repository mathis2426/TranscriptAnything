import { describe, expect, it } from "vitest";
import type { Segment } from "@/types/core";
import { emptyLiveState, liveReducer, orderedSegments } from "./liveStore";

function seg(id: number, rev: number, text: string): Segment {
  return {
    id,
    rev,
    state: "provisional",
    track: "mic",
    speaker: null,
    words: text.split(" ").map((t, i) => ({ text: t, t0: i, t1: i + 1, confidence: null, lang: null })),
    stable_len: 0,
    edits: [],
  };
}

const ev = (segment: Segment) =>
  ({ type: "event", event: { type: "segment_updated", job_id: "j", segment } }) as const;

describe("liveReducer", () => {
  it("keeps segments in order of appearance and updates them in place", () => {
    let s = liveReducer(emptyLiveState, ev(seg(1, 0, "on")));
    s = liveReducer(s, ev(seg(2, 0, "rendez-vous")));
    s = liveReducer(s, ev(seg(1, 1, "on doit")));
    expect(orderedSegments(s).map((x) => [x.id, x.rev])).toEqual([
      [1, 1],
      [2, 0],
    ]);
  });

  it("ignores events older than the shown revision", () => {
    let s = liveReducer(emptyLiveState, ev(seg(1, 2, "on doit push")));
    const before = s;
    s = liveReducer(s, ev(seg(1, 1, "on doit")));
    expect(s.byId[1]!.rev).toBe(2);
    expect(s.staleDropped).toBe(1);
    // The same revision again is a no-op.
    expect(liveReducer(before, ev(seg(1, 2, "x")))).toBe(before);
  });

  it("ignores non-segment events and resets", () => {
    const s = liveReducer(emptyLiveState, ev(seg(1, 0, "a")));
    expect(
      liveReducer(s, { type: "event", event: { type: "completed", job_id: "j", transcript_id: "t" } }),
    ).toBe(s);
    expect(liveReducer(s, { type: "reset" })).toEqual(emptyLiveState);
  });
});
