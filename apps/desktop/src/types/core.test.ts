import { describe, expect, it } from "vitest";
import fixtures from "@/fixtures/core.json";
import {
  type Edit,
  type LanguageProfile,
  type Segment,
  isEdit,
  isJobEvent,
  isJobRequest,
  isLang,
  isLanguageProfile,
  isLatencyPreset,
  isLiveParams,
  isSegment,
  isTranscript,
  profileSupportsLive,
} from "./core";

// The fixtures are checked against Rust by `src-tauri/src/lib.rs` (round trip
// through the ta-core types), so they are exactly what Rust produces.

describe("TS types accept the JSON produced by ta-core", () => {
  it("reference examples", () => {
    const edit: unknown = JSON.parse(
      '{"op":"delete","span":{"start":2,"end":5},"reason":"self_repair"}',
    );
    expect(isEdit(edit)).toBe(true);
    // Compile-time check: the literal matches the TS type.
    const typed: Edit = { op: "delete", span: { start: 2, end: 5 }, reason: "self_repair" };
    expect(edit).toEqual(typed);

    const profile: unknown = JSON.parse('{"kind":"fr_en_mixed"}');
    expect(isLanguageProfile(profile)).toBe(true);
    const typedProfile: LanguageProfile = { kind: "fr_en_mixed" };
    expect(profile).toEqual(typedProfile);
  });

  it.each(fixtures.edits)("edit %j", (e) => expect(isEdit(e)).toBe(true));
  it.each(fixtures.language_profiles)("profile %j", (p) =>
    expect(isLanguageProfile(p)).toBe(true),
  );
  it.each(fixtures.langs)("lang %j", (l) => expect(isLang(l)).toBe(true));
  it.each(fixtures.latency_presets)("preset %j", (p) => expect(isLatencyPreset(p)).toBe(true));
  it.each(fixtures.live_params_by_slider)("live params %#", ({ params }) =>
    expect(isLiveParams(params)).toBe(true),
  );
  it.each(fixtures.job_requests)("job request %#", (r) => expect(isJobRequest(r)).toBe(true));
  it.each(fixtures.job_events)("job event %#", (e) => expect(isJobEvent(e)).toBe(true));

  it("segment and transcript", () => {
    expect(isSegment(fixtures.segment)).toBe(true);
    expect(isTranscript(fixtures.transcript)).toBe(true);
  });

  it("rejects shapes Rust would not produce", () => {
    expect(isEdit({ op: "delete", span: [2, 5], reason: "self_repair" })).toBe(false);
    expect(isEdit({ op: "delete", span: { start: 2, end: 5 }, reason: "SelfRepair" })).toBe(false);
    expect(isLanguageProfile("fr_en_mixed")).toBe(false);
    expect(isLang({ Other: "de" })).toBe(false);
    const { confidence: _dropped, ...noConfidence } = fixtures.segment.words[0]!;
    const seg = { ...fixtures.segment, words: [noConfidence] };
    expect(isSegment(seg)).toBe(false);
    expect(isJobEvent({ type: "SegmentUpdated", job_id: "x", segment: fixtures.segment })).toBe(
      false,
    );
  });

  it("supports_live mirrors Rust", () => {
    const expected = [true, true, true, false, false];
    fixtures.language_profiles.forEach((p, i) => {
      expect(profileSupportsLive(p as LanguageProfile)).toBe(expected[i]);
    });
  });

  it("segment fixture is usable as a Segment", () => {
    const seg = fixtures.segment as Segment;
    expect(seg.words).toHaveLength(seg.stable_len);
  });
});
