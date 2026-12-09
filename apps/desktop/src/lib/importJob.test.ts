import { describe, expect, it } from "vitest";
import type { Segment, Transcript } from "@/types/core";
import {
  type ImportStatus,
  emptyImportState,
  etaMinutes,
  fileName,
  formatClock,
  idleStatus,
  importReducer,
  isImportStatus,
  looksLikeYoutubeUrl,
  shownSegments,
  stepStates,
  transcriptText,
} from "./importJob";

function seg(id: number, t0: number, words: string[], rev = 1): Segment {
  return {
    id,
    rev,
    state: "final",
    track: "file",
    speaker: null,
    stable_len: words.length,
    words: words.map((text, i) => ({ text, t0: t0 + i * 0.3, t1: t0 + (i + 1) * 0.3, confidence: null, lang: null })),
    edits: [],
  };
}

function running(jobId: string, over: Partial<ImportStatus> = {}): ImportStatus {
  return {
    ...idleStatus({ kind: "french" }),
    job_id: jobId,
    phase: "running",
    source: { kind: "url", url: "https://youtu.be/abc" },
    steps: ["tools", "video", "extract", "models", "transcribe"],
    step: "video",
    fraction: 0.4,
    ...over,
  };
}

function transcript(id: string, segments: Segment[]): Transcript {
  return {
    id,
    title: "Vidéo",
    source: { kind: "url", url: "https://youtu.be/abc" },
    created_at: "2026-12-09T10:00:00Z",
    duration: 12,
    profile: { kind: "french" },
    speakers: [],
    segments,
    chapters: [],
    summary: null,
  };
}

describe("importReducer", () => {
  it("collects the segments of the running job and ignores other jobs", () => {
    let s = importReducer(emptyImportState, { type: "status", status: running("j1") });
    expect(s.jobId).toBe("j1");
    s = importReducer(s, { type: "job_event", event: { type: "segment_updated", job_id: "j1", segment: seg(1, 0, ["Bonjour"]) } });
    s = importReducer(s, { type: "job_event", event: { type: "segment_updated", job_id: "old", segment: seg(9, 0, ["x"]) } });
    s = importReducer(s, { type: "job_event", event: { type: "progress", job_id: "j1", stage: "transcribing", fraction: 0.5 } });
    expect(shownSegments(s).map((x) => x.id)).toEqual([1]);
  });

  it("keeps the finished transcript, and forgets everything on a new job", () => {
    let s = importReducer(emptyImportState, { type: "status", status: running("j1") });
    s = importReducer(s, { type: "job_event", event: { type: "segment_updated", job_id: "j1", segment: seg(1, 0, ["a"]) } });
    s = importReducer(s, { type: "finished", transcript: transcript("other", []) });
    expect(s.transcript).toBeNull();
    s = importReducer(s, { type: "finished", transcript: transcript("j1", [seg(1, 0, ["a"]), seg(2, 3, ["b"])]) });
    expect(shownSegments(s)).toHaveLength(2);

    s = importReducer(s, { type: "status", status: running("j2") });
    expect(s.jobId).toBe("j2");
    expect(s.transcript).toBeNull();
    expect(shownSegments(s)).toEqual([]);
  });

  it("resets to an idle status that keeps the profile", () => {
    let s = importReducer(emptyImportState, { type: "status", status: running("j1", { phase: "cancelled" }) });
    s = importReducer(s, { type: "reset" });
    expect(s.status?.phase).toBe("idle");
    expect(s.status?.profile).toEqual({ kind: "french" });
    expect(s.jobId).toBeNull();
    expect(importReducer(emptyImportState, { type: "reset" })).toBe(emptyImportState);
  });
});

describe("stepStates", () => {
  it("marks done, active and pending steps", () => {
    expect(stepStates(running("j", { step: "extract" })).map((x) => x.state)).toEqual([
      "done",
      "done",
      "active",
      "pending",
      "pending",
    ]);
  });

  it("stops the current step when cancelled or failed, all done when finished", () => {
    expect(stepStates(running("j", { phase: "cancelled", step: "video" }))[1]?.state).toBe("stopped");
    expect(stepStates(running("j", { phase: "finished", step: null })).every((x) => x.state === "done")).toBe(true);
  });
});

describe("helpers", () => {
  it("recognises YouTube links only", () => {
    expect(looksLikeYoutubeUrl("https://www.youtube.com/watch?v=abc")).toBe(true);
    expect(looksLikeYoutubeUrl(" https://youtu.be/abc ")).toBe(true);
    expect(looksLikeYoutubeUrl("https://m.youtube.com/watch?v=abc")).toBe(true);
    expect(looksLikeYoutubeUrl("https://notyoutube.com/watch?v=abc")).toBe(false);
    expect(looksLikeYoutubeUrl("ftp://youtube.com/x")).toBe(false);
    expect(looksLikeYoutubeUrl("youtube")).toBe(false);
  });

  it("formats clocks and remaining time", () => {
    expect(formatClock(0)).toBe("0:00");
    expect(formatClock(75.9)).toBe("1:15");
    expect(formatClock(3725)).toBe("1:02:05");
    expect(etaMinutes(null)).toBeUndefined();
    expect(etaMinutes(30)).toBeNull();
    expect(etaMinutes(150)).toBe(3);
  });

  it("writes the transcript as timestamped lines", () => {
    const text = transcriptText([seg(1, 0, ["Bonjour", ",", "tout", "le", "monde", "."]), seg(2, 65, ["Merci"])]);
    expect(text).toBe("[0:00] Bonjour, tout le monde.\n[1:05] Merci");
  });

  it("takes the file name of Windows and POSIX paths", () => {
    expect(fileName("C:\\Users\\Moi\\Vidéos\\réunion.mp4")).toBe("réunion.mp4");
    expect(fileName("/home/me/a.wav")).toBe("a.wav");
  });

  it("checks the status payload", () => {
    expect(isImportStatus(running("j"))).toBe(true);
    expect(isImportStatus({ ...running("j"), step: "dance" })).toBe(false);
    expect(isImportStatus({ phase: "idle" })).toBe(false);
  });
});
