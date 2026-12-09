import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { isTranscript } from "@/types/core";
import { idleStatus, isImportStatus } from "./importJob";
import { createMockImportBackend } from "./importMock";
import {
  type SummaryStatus,
  createMockSummaryApi,
  idleSummaryStatus,
  isSummaryStatus,
  summaryPercent,
} from "./summaryJob";

describe("summary status guard", () => {
  it("accepts what Rust sends", () => {
    const status: SummaryStatus = {
      ...idleSummaryStatus,
      job_id: "summary-1",
      transcript_id: "t",
      phase: "failed",
      error: "Pour écrire le résumé…",
      missing: [{ id: "llama-server", name: "Moteur d'IA locale (llama.cpp)" }],
    };
    expect(isSummaryStatus(status)).toBe(true);
    expect(isSummaryStatus({ ...status, phase: "done" })).toBe(false);
    expect(isSummaryStatus({ ...status, step: "thinking" })).toBe(false);
    const finished = {
      ...status,
      phase: "finished",
      summary: {
        overview: "o",
        key_points: [],
        decisions: [],
        actions: [{ what: "a", owner: "", due: "", t: 12 }],
        open_questions: [],
        sections: [{ t0: 0, t1: 600, title: "Budget", text: "…" }],
      },
    };
    expect(isSummaryStatus(finished)).toBe(true);
    expect(summaryPercent({ ...status, fraction: 0.456 })).toBe(46);
  });
});

describe("mock summary", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("goes through the steps to a summary with an outline", async () => {
    const api = createMockSummaryApi(10);
    const seen: SummaryStatus[] = [];
    api.subscribe((s) => seen.push(s));
    expect((await api.availability()).ready).toBe(true);
    const first = await api.start("t1");
    expect(first.phase).toBe("running");
    // Joining the running summary does not start another.
    expect((await api.start("t1")).job_id).toBe(first.job_id);
    await vi.advanceTimersByTimeAsync(200);
    const last = seen.at(-1);
    expect(last?.phase).toBe("finished");
    expect(last?.summary?.sections?.length).toBeGreaterThan(0);
    const steps = new Set(seen.map((s) => s.step));
    expect([...steps]).toEqual(expect.arrayContaining(["loading_model", "analysing", "merging", "saving"]));
  });

  it("can be cancelled", async () => {
    const api = createMockSummaryApi(10);
    await api.start("t1");
    const s = await api.cancel();
    expect(s.phase).toBe("cancelled");
  });
});

describe("YouTube subtitles in the import mock", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  const url = { kind: "url" as const, url: "https://youtu.be/dQw4w9WgXcQ" };

  it("uses the subtitles by default: no download, no transcription", async () => {
    const backend = createMockImportBackend();
    let finished: unknown = null;
    backend.subscribe({ status: () => undefined, jobEvent: () => undefined, finished: (t) => (finished = t), drop: () => undefined });
    const started = await backend.start(url, { kind: "french" }, { use_subtitles: true });
    expect(started.steps).toEqual(["tools", "subtitles"]);
    await vi.advanceTimersByTimeAsync(60_000);
    const done = await backend.status();
    expect(isImportStatus(done)).toBe(true);
    expect(done.phase).toBe("finished");
    expect(done.report).toBeNull();
    expect(done.provenance).toEqual({ kind: "subtitles", engine: "youtube-subtitles", automatic: true, lang: "fr" });
    expect(isTranscript(finished)).toBe(true);
  });

  it("transcribes locally when the option is off", async () => {
    const backend = createMockImportBackend();
    const started = await backend.start(url, { kind: "french" }, { use_subtitles: false });
    expect(started.steps).toEqual(["tools", "video", "extract", "models", "transcribe"]);
    await backend.cancel();
  });

  it("older statuses without provenance stay valid", () => {
    const status = idleStatus({ kind: "french" });
    delete status.provenance;
    expect(isImportStatus({ ...status, steps: ["subtitles"], step: "subtitles" })).toBe(true);
  });
});
