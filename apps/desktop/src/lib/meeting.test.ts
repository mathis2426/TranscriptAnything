import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import fixture from "@/fixtures/meeting-status.json";
import {
  type MeetingApi,
  type MeetingStatus,
  defaultMeetingTitle,
  formatElapsed,
  idleMeetingStatus,
  isMeetingStatus,
  isRecording,
  meetingSteps,
  peakDb,
} from "./meeting";
import { createMockMeetingApi } from "./meetingMock";

describe("meeting status guard", () => {
  it("accepts what Rust sends (shared fixture)", () => {
    expect(isMeetingStatus(fixture.recording)).toBe(true);
    expect(isMeetingStatus(fixture.transcribing)).toBe(true);
    expect(isMeetingStatus(idleMeetingStatus())).toBe(true);
  });

  it("rejects unknown phases, steps and missing levels", () => {
    expect(isMeetingStatus({ ...fixture.recording, phase: "listening" })).toBe(false);
    expect(isMeetingStatus({ ...fixture.transcribing, step: "diarize" })).toBe(false);
    expect(isMeetingStatus({ ...fixture.recording, mic: null })).toBe(false);
    expect(isMeetingStatus(null)).toBe(false);
  });
});

describe("view helpers", () => {
  it("formats the elapsed time like a recorder", () => {
    expect(formatElapsed(0)).toBe("00:00");
    expect(formatElapsed(65.9)).toBe("01:05");
    expect(formatElapsed(3600 + 2 * 60 + 9)).toBe("1:02:09");
    expect(formatElapsed(-3)).toBe("00:00");
  });

  it("converts the linear peak to dBFS", () => {
    expect(peakDb(1)).toBe(0);
    expect(peakDb(0.1)).toBeCloseTo(-20);
    expect(peakDb(0)).toBe(-120);
  });

  it("lists the participants step only when the computer sound is recorded", () => {
    const status = fixture.transcribing as MeetingStatus;
    expect(meetingSteps(status)).toEqual([
      { step: "models", state: "done" },
      { step: "transcribe_mic", state: "done" },
      { step: "transcribe_system", state: "active" },
      { step: "save", state: "pending" },
    ]);
    const micOnly: MeetingStatus = { ...status, system_name: null, step: "transcribe_mic", phase: "failed" };
    expect(meetingSteps(micOnly)).toEqual([
      { step: "models", state: "done" },
      { step: "transcribe_mic", state: "stopped" },
      { step: "save", state: "pending" },
    ]);
    expect(meetingSteps({ ...status, phase: "finished", step: null }).every((s) => s.state === "done")).toBe(true);
  });

  it("names the meeting after its local date", () => {
    const date = new Date(2026, 11, 10, 14, 5);
    expect(defaultMeetingTitle(date, "fr")).toBe("Réunion du 10 décembre 2026 à 14:05");
    expect(defaultMeetingTitle(date, "en")).toBe("Meeting of 10 December 2026 at 14:05");
  });

  it("knows the recording phases", () => {
    expect(isRecording({ ...idleMeetingStatus(), phase: "paused" })).toBe(true);
    expect(isRecording({ ...idleMeetingStatus(), phase: "transcribing" })).toBe(false);
  });
});

describe("browser preview meeting", () => {
  let api: MeetingApi;
  let seen: MeetingStatus[];

  beforeEach(() => {
    vi.useFakeTimers();
    api = createMockMeetingApi();
    seen = [];
    api.subscribe((s) => seen.push(s));
  });
  afterEach(() => vi.useRealTimers());

  it("records, pauses, then transcribes to the end", async () => {
    const started = await api.start({ title: "Point", profile: { kind: "french" }, mic: null });
    expect(started.phase).toBe("recording");
    await expect(api.start({ title: null, profile: { kind: "french" }, mic: null })).rejects.toThrow();
    vi.advanceTimersByTime(1000);
    const last = seen.at(-1);
    expect(last?.elapsed_s).toBeCloseTo(1);
    expect(last && isMeetingStatus(last)).toBe(true);

    expect((await api.pause()).phase).toBe("paused");
    vi.advanceTimersByTime(1000);
    expect(seen.at(-1)?.elapsed_s).toBeCloseTo(1);
    await api.resume();

    expect((await api.stop()).phase).toBe("transcribing");
    vi.advanceTimersByTime(10_000);
    const done = seen.at(-1);
    expect(done?.phase).toBe("finished");
    expect(done?.segments).toBeGreaterThan(0);
  });

  it("can cancel the transcription and retry it", async () => {
    await api.start({ title: null, profile: { kind: "english" }, mic: { id: "x", name: "USB" } });
    expect(seen.at(-1)?.mic_name).toBe("USB");
    await api.stop();
    const cancelled = await api.cancel();
    expect(cancelled).toMatchObject({ phase: "cancelled", can_retry: true });
    await api.retry();
    vi.advanceTimersByTime(10_000);
    expect(seen.at(-1)?.phase).toBe("finished");
  });

  it("offers microphones with the hands-free flag", async () => {
    const mics = await api.microphones();
    expect(mics.some((m) => m.hands_free)).toBe(true);
    expect(mics.filter((m) => m.is_default)).toHaveLength(1);
  });
});
