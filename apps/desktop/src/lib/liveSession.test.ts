import { describe, expect, it } from "vitest";
import type { JobEvent, Segment, SegmentState } from "@/types/core";
import {
  type LiveSessionAction,
  type LiveSessionState,
  type LiveStatus,
  MAX_NOTICES,
  emptyLiveSession,
  isInjectionReport,
  isLiveStatus,
  isModelPresence,
  jobSeq,
  liveSessionReducer,
  sessionActive,
} from "./liveSession";
import { orderedSegments } from "./liveStore";

function seg(id: number, rev: number, text: string, state: SegmentState = "provisional"): Segment {
  return {
    id,
    rev,
    state,
    track: "mic",
    speaker: null,
    words: text.split(" ").map((t, i) => ({ text: t, t0: i, t1: i + 1, confidence: null, lang: null })),
    stable_len: 0,
    edits: [],
  };
}

const updated = (jobId: string, segment: Segment): LiveSessionAction => ({
  type: "job_event",
  event: { type: "segment_updated", job_id: jobId, segment },
});

function status(session: LiveStatus["session"], extra: Partial<LiveStatus> = {}): LiveStatus {
  return {
    armed: true,
    profile: { kind: "fr_en_mixed" },
    slider: 0.5,
    engines: { state: "ready", models: [] },
    session,
    start_pending: false,
    last_error: null,
    ...extra,
  };
}

const run = (actions: LiveSessionAction[], from: LiveSessionState = emptyLiveSession) =>
  actions.reduce(liveSessionReducer, from);

const texts = (s: LiveSessionState) =>
  orderedSegments(s.transcript).map((x) => x.words.map((w) => w.text).join(" "));

describe("liveSessionReducer", () => {
  it("applies revisions in order and ignores stale revs", () => {
    const s = run([
      updated("live-1", seg(1, 1, "on")),
      updated("live-1", seg(1, 3, "on doit push", "final")),
      // Late provisional revision: older rev, ignored.
      updated("live-1", seg(1, 2, "on doit pousser")),
      updated("live-1", seg(2, 1, "la feature")),
    ]);
    expect(texts(s)).toEqual(["on doit push", "la feature"]);
    expect(s.transcript.staleDropped).toBe(1);
    expect(s.jobId).toBe("live-1");
  });

  it("a new session clears the transcript, late events of the old one are dropped", () => {
    let s = run([updated("live-1", seg(1, 1, "premier"))]);
    s = run([{ type: "status", status: status({ state: "starting", job_id: "live-2", inject: true }) }], s);
    expect(s.jobId).toBe("live-2");
    expect(texts(s)).toEqual([]);
    s = run([updated("live-1", seg(1, 2, "premier tard")), updated("live-2", seg(1, 1, "second"))], s);
    expect(texts(s)).toEqual(["second"]);
    expect(s.staleJobEvents).toBe(1);
  });

  it("an event of a newer job switches even before its status arrives", () => {
    let s = run([updated("live-1", seg(1, 1, "un"))]);
    s = run([updated("live-10", seg(1, 1, "dix"))], s);
    expect(s.jobId).toBe("live-10");
    expect(texts(s)).toEqual(["dix"]);
    // Idle status does not clear what is shown.
    s = run([{ type: "status", status: status({ state: "idle" }) }], s);
    expect(texts(s)).toEqual(["dix"]);
  });

  it("collects warnings, failures, erase signals and injection errors as notices", () => {
    const warning: JobEvent = {
      type: "warning",
      job_id: "live-1",
      t_ms: 1200,
      warning: { kind: "engine_error", pass: 2, error: "boom" },
    };
    const s = run([
      { type: "job_event", event: warning },
      { type: "job_event", event: { type: "erase_previous_injection", job_id: "live-1", segment_id: 3 } },
      { type: "job_event", event: { type: "failed", job_id: "live-1", error: "micro absent" } },
      {
        type: "injection",
        report: { job_id: "live-1", actions: [], error: "presse-papier verrouillé" },
      },
      {
        type: "injection",
        report: { job_id: "live-1", actions: [{ type: "inject", value: "Bonjour " }], error: null },
      },
    ]);
    expect(s.notices.map((n) => n.kind)).toEqual(["warning", "erase", "failed", "injection_error"]);
    const first = s.notices[0];
    expect(first?.kind === "warning" && first.warning.kind).toBe("engine_error");
    expect(s.lastInjection?.actions).toEqual([{ type: "inject", value: "Bonjour " }]);
    expect(new Set(s.notices.map((n) => n.id)).size).toBe(4);
  });

  it("keeps only the latest notices", () => {
    const actions: LiveSessionAction[] = Array.from({ length: MAX_NOTICES + 3 }, (_, i) => ({
      type: "job_event",
      event: { type: "failed", job_id: "live-1", error: `e${i}` },
    }));
    const s = run(actions);
    expect(s.notices).toHaveLength(MAX_NOTICES);
    const last = s.notices.at(-1);
    expect(last?.kind === "failed" && last.error).toBe(`e${MAX_NOTICES + 2}`);
  });

  it("clear empties transcript and notices but keeps the status", () => {
    let s = run([
      { type: "status", status: status({ state: "listening", job_id: "live-1", inject: false }) },
      updated("live-1", seg(1, 1, "x")),
      { type: "job_event", event: { type: "failed", job_id: "live-1", error: "e" } },
    ]);
    expect(sessionActive(s.status)).toBe(true);
    s = liveSessionReducer(s, { type: "clear" });
    expect(texts(s)).toEqual([]);
    expect(s.notices).toEqual([]);
    expect(s.status?.session.state).toBe("listening");
  });
});

describe("guards", () => {
  it("accept what Rust serialises and reject malformed payloads", () => {
    const st = status(
      { state: "listening", job_id: "live-3", inject: true },
      { engines: { state: "loading", step: 2, total: 3, current: "Nemotron" } },
    );
    expect(isLiveStatus(st)).toBe(true);
    expect(isLiveStatus({ ...st, engines: { state: "loading" } })).toBe(false);
    expect(isLiveStatus({ ...st, session: { state: "listening" } })).toBe(false);
    expect(
      isInjectionReport({ job_id: "live-1", actions: [{ type: "backspace", value: 19 }], error: null }),
    ).toBe(true);
    expect(isInjectionReport({ job_id: "live-1", actions: [{ type: "backspace" }], error: null })).toBe(
      false,
    );
    expect(
      isModelPresence({
        role: "final_pass2",
        model_id: "qwen3-asr-0.6b",
        name: "Qwen3-ASR 0.6B",
        present: false,
        path: "C:/m/qwen3-asr-0.6b",
        problem: "introuvable",
      }),
    ).toBe(true);
    const substitute = {
      role: "final_pass2",
      model_id: "qwen3-asr-0.6b",
      name: "Qwen3-ASR 0.6B",
      present: true,
      path: "C:/m/qwen3-asr-0.6b",
      problem: null,
    };
    expect(isModelPresence({ ...substitute, replaces: "Qwen3-ASR 1.7B" })).toBe(true);
    expect(isModelPresence({ ...substitute, replaces: 17 })).toBe(false);
    expect(
      isModelPresence({
        ...substitute,
        role: "live_pass1",
        replaces: "Kyutai STT 1B (en_fr)",
        reason: "version sans carte graphique",
      }),
    ).toBe(true);
    expect(isModelPresence({ ...substitute, gpu: "NVIDIA GeForce RTX 3060 · bf16" })).toBe(true);
    expect(isModelPresence({ ...substitute, reason: 1 })).toBe(false);
    expect(isModelPresence({ ...substitute, gpu: false })).toBe(false);
    expect(jobSeq("live-12")).toBe(12);
    expect(jobSeq(null)).toBe(-1);
    expect(sessionActive(status({ state: "idle" }, { start_pending: true }))).toBe(true);
    expect(sessionActive(status({ state: "idle" }))).toBe(false);
  });
});
