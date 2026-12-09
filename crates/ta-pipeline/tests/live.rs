//! Deterministic tests of the live pipeline: manual scheduling, simulated
//! clock, fake engines from `ta_core::testing` and scripted ones from
//! `ta_pipeline::sim`.

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ta_core::Result;
use ta_core::asr::{AsrEngine, AsrOptions, AsrOutput, EngineInfo, Hypothesis, StreamingAsr};
use ta_core::audio::{AudioChunk, ENGINE_SAMPLE_RATE, Track};
use ta_core::edit::EditReason;
use ta_core::lang::Lang;
use ta_core::latency::LatencyPreset;
use ta_core::llm::LlmClient;
use ta_core::testing::{EnergyVad, FakeAsr, FakeLlm, FakeStreamingAsr};
use ta_core::transcript::{Segment, SegmentState, Word};
use ta_pipeline::sim::{Scenario, ScriptedAsr, SimSelfRepairLlm, drive};
use ta_pipeline::{
    Clock, LiveConfig, LiveEngines, LiveEvent, LivePipeline, LiveReport, LiveWarning, LlmCleaner,
    SaturationPolicy, Scheduling, SessionMode, SimClock, SystemClock, TranscriptView,
};

const DELETE_1_4: &str =
    r#"{"edits":[{"op":"delete","span":{"start":1,"end":4},"reason":"self_repair"}]}"#;

struct Run {
    events: Vec<LiveEvent>,
    report: LiveReport,
    asr: Arc<ScriptedAsr>,
}

fn cleaner(llm: Option<Arc<dyn LlmClient>>, mode: SessionMode) -> Arc<LlmCleaner> {
    Arc::new(LlmCleaner::new(llm, mode.clean_mode()))
}

fn pipeline(
    sc: &Scenario,
    cfg: LiveConfig,
    llm: Option<Arc<dyn LlmClient>>,
    clock: &SimClock,
) -> (LivePipeline, Arc<ScriptedAsr>) {
    let asr = Arc::new(sc.batch_asr());
    let engines = LiveEngines {
        streaming: Box::new(sc.streaming_asr()),
        vad: Box::new(EnergyVad::new(cfg.vad_config())),
        asr: asr.clone(),
        cleaner: cleaner(llm, cfg.mode),
    };
    let p = LivePipeline::new(cfg, engines, Arc::new(clock.clone()), Scheduling::Manual);
    (p, asr)
}

/// Runs a scenario with every pass run as soon as possible.
fn run(sc: &Scenario, cfg: LiveConfig, llm: Option<Arc<dyn LlmClient>>) -> Run {
    run_with(sc, cfg, llm, |p| p.run_until_idle())
}

fn run_with(
    sc: &Scenario,
    cfg: LiveConfig,
    llm: Option<Arc<dyn LlmClient>>,
    step: impl FnMut(&mut LivePipeline),
) -> Run {
    let clock = SimClock::new();
    let (mut p, asr) = pipeline(sc, cfg, llm, &clock);
    let rx = p.events();
    let mut events = Vec::new();
    let mut step = step;
    drive(&mut p, &sc.chunks(20, Track::Mic), &clock, |p| {
        step(p);
        events.extend(rx.drain());
    });
    let report = p.finish();
    events.extend(rx.drain());
    assert!(rx.is_closed());
    Run {
        events,
        report,
        asr,
    }
}

fn segments(events: &[LiveEvent]) -> Vec<&Segment> {
    events.iter().filter_map(LiveEvent::segment).collect()
}

fn by_id(events: &[LiveEvent]) -> BTreeMap<u64, Vec<&Segment>> {
    let mut map: BTreeMap<u64, Vec<&Segment>> = BTreeMap::new();
    for s in segments(events) {
        map.entry(s.id).or_default().push(s);
    }
    map
}

/// Revisions of each segment: `rev` strictly increasing, state never going
/// back, only `Sealed` after `Sealed`, ending sealed.
fn check_revisions(events: &[LiveEvent]) {
    for (id, revs) in by_id(events) {
        for pair in revs.windows(2) {
            assert!(
                pair[1].rev > pair[0].rev,
                "segment {id}: rev not increasing"
            );
            assert!(
                pair[1].state >= pair[0].state,
                "segment {id}: {:?} after {:?}",
                pair[1].state,
                pair[0].state
            );
        }
        assert_eq!(revs.last().unwrap().state, SegmentState::Sealed, "{id}");
    }
}

fn texts(s: &Segment) -> Vec<&str> {
    s.words.iter().map(|w| w.text.as_str()).collect()
}

fn balanced(mode: SessionMode) -> LiveConfig {
    LiveConfig::preset(LatencyPreset::Balanced, mode)
}

#[test]
fn simple_utterance_with_core_fakes() {
    let cfg = balanced(SessionMode::Meeting);
    let llm = Arc::new(FakeLlm::default());
    let engines = LiveEngines {
        streaming: Box::new(FakeStreamingAsr::new(vec!["on", "doit", "push"])),
        vad: Box::new(EnergyVad::new(cfg.vad_config())),
        asr: Arc::new(FakeAsr {
            script: vec!["on", "doit", "push", "la", "feature"],
        }),
        cleaner: cleaner(Some(llm.clone()), cfg.mode),
    };
    let clock = SimClock::new();
    let mut p = LivePipeline::new(cfg, engines, Arc::new(clock.clone()), Scheduling::Manual);
    let rx = p.events();
    // 1.2 s of tone, then silence until the VAD ends the utterance (1.77 s).
    let sr = ENGINE_SAMPLE_RATE as usize;
    let mut audio: Vec<f32> = (0..sr * 12 / 10)
        .map(|i| (i as f32 * 0.1).sin() * 0.3)
        .collect();
    audio.resize(sr * 178 / 100, 0.0);
    let chunks: Vec<AudioChunk> = audio
        .chunks(sr / 50)
        .enumerate()
        .map(|(i, c)| AudioChunk {
            track: Track::Mic,
            sample_rate: ENGINE_SAMPLE_RATE,
            t0: i as f64 * 0.02,
            samples: c.to_vec(),
        })
        .collect();
    let mut events = Vec::new();
    drive(&mut p, &chunks, &clock, |p| {
        p.run_until_idle();
        events.extend(rx.drain());
    });
    let report = p.finish();
    events.extend(rx.drain());

    check_revisions(&events);
    let segs = segments(&events);
    let states: Vec<SegmentState> = segs.iter().map(|s| s.state).collect();
    use SegmentState::*;
    assert_eq!(
        states,
        [
            Provisional,
            Provisional,
            Provisional,
            Final,
            Cleaned,
            Sealed
        ]
    );
    assert_eq!(texts(segs[2]), ["on", "doit", "push"]);
    assert_eq!(texts(segs[3]), ["on", "doit", "push", "la", "feature"]);
    assert_eq!(segs[3].stable_len, 5);
    assert_eq!(report.segments.len(), 1);
    // Meeting mode, no self-repair marker: the LLM is not called.
    assert!(llm.requests.lock().unwrap().is_empty());
    let m = &report.metrics;
    assert_eq!(m.utterances.len(), 1);
    assert!(m.ttft.mean.unwrap() > 0.0);
    // Final emitted when the VAD fires (1.77 s) for speech ending at 1.2 s.
    assert!((m.finalization.mean.unwrap() - 580.0).abs() < 30.0, "{m:?}");
}

#[test]
fn two_utterances_are_aligned_with_context() {
    let sc = Scenario::new()
        .say(0.3, "on doit push@en la feature@en")
        .say(3.0, "avant la deadline@en");
    let r = run(&sc, balanced(SessionMode::Meeting), None);
    check_revisions(&r.events);
    let segs = &r.report.segments;
    assert_eq!(segs.len(), 2);
    assert_eq!(texts(&segs[0]), ["on", "doit", "push", "la", "feature"]);
    assert_eq!(texts(&segs[1]), ["avant", "la", "deadline"]);
    assert!(segs[0].t1().unwrap() < segs[1].t0().unwrap());
    // Pass 2 of the second utterance gets the first as context.
    let reqs = r.asr.requests.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].context, None);
    assert_eq!(reqs[1].context.as_deref(), Some("on doit push la feature"));
    // Revisions of segment 1 never mention segment 2 words.
    for s in segments(&r.events).iter().filter(|s| s.id == 1) {
        assert!(!texts(s).contains(&"deadline"));
    }
}

#[test]
fn self_repair_is_cleaned_by_edits() {
    let sc = Scenario::new().say(0.4, "rendez-vous lundi non pardon mardi");
    let llm = Arc::new(FakeLlm::with_answers([DELETE_1_4]));
    let r = run(&sc, balanced(SessionMode::Meeting), Some(llm.clone()));
    check_revisions(&r.events);
    let seg = &r.report.segments[0];
    assert_eq!(seg.verbatim(), "rendez-vous lundi non pardon mardi");
    assert_eq!(seg.clean(), "rendez-vous mardi");
    assert_eq!(seg.edits[0].reason, EditReason::SelfRepair);
    assert_eq!(llm.requests.lock().unwrap().len(), 1);
    let cleaned = segments(&r.events)
        .into_iter()
        .find(|s| s.state == SegmentState::Cleaned)
        .unwrap();
    assert_eq!(cleaned.clean(), "rendez-vous mardi");
    assert_eq!(r.report.metrics.counters.llm_calls, 1);
}

#[test]
fn code_switching_is_kept_and_translation_refused() {
    let sc = Scenario::new().say(
        0.4,
        "euh on doit push@en la feature@en avant la deadline@en",
    );
    let translate = r#"{"edits":[{"op":"replace","span":{"start":2,"end":3},"with":["pousser"],"reason":"glossary"}]}"#;
    let llm = Arc::new(FakeLlm::with_answers([translate, translate]));
    // Dictation: the LLM always runs.
    let r = run(&sc, balanced(SessionMode::Dictation), Some(llm.clone()));
    let seg = &r.report.segments[0];
    let langs: Vec<Option<Lang>> = seg.words.iter().map(|w| w.lang.clone()).collect();
    assert_eq!(langs[3], Some(Lang::En));
    assert_eq!(langs[1], Some(Lang::Fr));
    assert_eq!(langs[8], Some(Lang::En));
    // Translation refused twice → rules only ("euh" removed).
    assert_eq!(seg.clean(), "on doit push la feature avant la deadline");
    assert_eq!(llm.requests.lock().unwrap().len(), 2);
    assert!(
        r.events
            .iter()
            .any(|e| matches!(e.warning(), Some(LiveWarning::EngineError { pass: 3, .. })))
    );
}

#[test]
fn stale_results_and_revisions_are_ignored() {
    let sc = Scenario::new().say(0.4, "rendez-vous lundi non pardon mardi");
    let cfg = balanced(SessionMode::Meeting);
    let llm = Arc::new(FakeLlm::with_answers([DELETE_1_4]));
    let clock = SimClock::new();
    let (mut p, _) = pipeline(&sc, cfg, Some(llm.clone()), &clock);
    let rx = p.events();
    // Passes 1 and 2 only: the LLM cleaning stays queued.
    drive(&mut p, &sc.chunks(20, Track::Mic), &clock, |p| {
        p.run_pass1();
        p.run_pass2(usize::MAX);
    });
    assert_eq!(p.clean_queue_len(), 1);
    // The consumer did not read anything yet: queued partials were dropped
    // as soon as a newer revision of the same segment arrived.
    assert!(rx.dropped_stale() > 0);
    let pending = rx.drain();
    let states: Vec<SegmentState> = segments(&pending).iter().map(|s| s.state).collect();
    assert_eq!(states, [SegmentState::Final]);

    // The segment is sealed before its cleaning ran.
    clock.advance(Duration::from_secs(6));
    p.tick();
    let sealed = rx.drain();
    assert_eq!(segments(&sealed)[0].state, SegmentState::Sealed);
    // The late cleaning is ignored (no LLM call, no revision)…
    p.run_pass3(usize::MAX);
    assert!(rx.drain().is_empty());
    assert!(llm.requests.lock().unwrap().is_empty());
    assert_eq!(p.metrics().counters.stale_results_ignored, 1);
    // …and done by the end-of-session pass instead.
    let report = p.finish();
    let end = rx.drain();
    let last = segments(&end).last().copied().unwrap().clone();
    assert_eq!(last.state, SegmentState::Sealed);
    assert_eq!(last.clean(), "rendez-vous mardi");
    assert_eq!(report.segments[0].clean(), "rendez-vous mardi");

    // UI side: revisions applied out of order are ignored.
    let mut view = TranscriptView::new();
    let mut all: Vec<LiveEvent> = pending.into_iter().chain(sealed).chain(end).collect();
    all.reverse();
    let applied = all.iter().filter(|e| view.apply(e)).count();
    assert_eq!(applied, 1);
    assert_eq!(view.stale_ignored(), all.len() as u64 - 1);
    assert_eq!(view.text(true), "rendez-vous mardi");
}

#[test]
fn forced_cut_depends_on_preset() {
    // 50 words of continuous speech = 20 s.
    let text = vec!["mot"; 50].join(" ");
    let sc = Scenario::new().say(0.2, &text);
    let expected = [
        (LatencyPreset::Instant, 3),
        (LatencyPreset::Balanced, 2),
        (LatencyPreset::Accurate, 1),
    ];
    for (preset, n) in expected {
        let r = run(&sc, LiveConfig::preset(preset, SessionMode::Meeting), None);
        check_revisions(&r.events);
        let segs = &r.report.segments;
        assert_eq!(segs.len(), n, "{preset:?}");
        // Every word exactly once, in order.
        let words: usize = segs.iter().map(|s| s.words.len()).sum();
        assert_eq!(words, 50, "{preset:?}");
        for pair in segs.windows(2) {
            assert!(pair[0].t1().unwrap() <= pair[1].t0().unwrap());
        }
        let forced = r
            .report
            .metrics
            .utterances
            .iter()
            .filter(|u| u.forced_cut)
            .count();
        assert_eq!(forced, n - 1, "{preset:?}");
        let max = f64::from(preset.params().max_utterance_s);
        for s in segs {
            assert!(s.t1().unwrap() - s.t0().unwrap() <= max + 0.5);
        }
    }
}

#[test]
fn presets_change_behaviour() {
    let sc = Scenario::demo();
    let mut out = BTreeMap::new();
    for preset in [
        LatencyPreset::Instant,
        LatencyPreset::Balanced,
        LatencyPreset::Accurate,
    ] {
        let llm = Arc::new(FakeLlm::default());
        let clock = SimClock::new();
        let cfg = LiveConfig::preset(preset, SessionMode::Meeting);
        let (mut p, asr) = pipeline(&sc, cfg, Some(llm.clone()), &clock);
        let rx = p.events();
        let mut events = Vec::new();
        drive(&mut p, &sc.chunks(20, Track::Mic), &clock, |p| {
            p.run_until_idle();
            events.extend(rx.drain());
        });
        let live_llm_calls = llm.requests.lock().unwrap().len();
        let report = p.finish();
        events.extend(rx.drain());
        check_revisions(&events);
        assert_eq!(report.segments.len(), 4, "{preset:?}");
        let provisional: Vec<&Segment> = segments(&events)
            .into_iter()
            .filter(|s| s.state == SegmentState::Provisional)
            .collect();
        let tails = provisional
            .iter()
            .filter(|s| s.stable_len < s.words.len())
            .count();
        let prompts: Vec<String> = llm
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.messages[1].content.clone())
            .collect();
        let contexts: Vec<Option<String>> = asr
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|o| o.context.clone())
            .collect();
        out.insert(
            preset as u8,
            (
                provisional.len(),
                tails,
                live_llm_calls,
                prompts,
                contexts,
                report.metrics,
            ),
        );
    }
    let (i, b, a) = (&out[&0], &out[&1], &out[&2]);
    // More, finer-grained partials for Instant; stable prefix only for
    // Accurate.
    assert!(i.0 > b.0 && b.0 > a.0, "{} {} {}", i.0, b.0, a.0);
    assert!(i.1 > 0 && b.1 > 0);
    assert_eq!(a.1, 0);
    // Faster first words and finalisation for Instant.
    assert!(i.5.ttft.p50 < b.5.ttft.p50 && b.5.ttft.p50 < a.5.ttft.p50);
    let fin = |m: &ta_pipeline::LiveMetrics| m.finalization.mean.unwrap();
    assert!(fin(&i.5) < fin(&b.5) && fin(&b.5) < fin(&a.5));
    // Cleaning: Instant has no live LLM call, only at the end; the others
    // call it live (meeting mode: only on the two self-repairs).
    assert_eq!(i.2, 0);
    assert_eq!(i.3.len(), 4, "two self-repairs × two attempts at the end");
    assert_eq!(b.2, 4);
    // Accurate shows the previous sentence to the LLM (two-sentence window).
    assert!(!b.3[0].contains("deadline"));
    assert!(a.3[0].contains("deadline") && a.3[0].contains("rendez-vous"));
    // Pass-2 context: none / 1 utterance / 2 utterances.
    assert!(i.4.iter().all(Option::is_none));
    assert_eq!(
        b.4[2].as_deref(),
        Some("rendez-vous lundi non pardon mardi")
    );
    assert!(
        a.4[2]
            .as_deref()
            .unwrap()
            .starts_with("on doit push la feature")
    );
}

#[test]
fn saturated_queue_defers_or_disables_cleaning() {
    for policy in [SaturationPolicy::Defer, SaturationPolicy::Disable] {
        let sc = Scenario::demo();
        let mut cfg = balanced(SessionMode::Dictation);
        cfg.clean_queue_threshold = 2;
        cfg.saturation = policy;
        let llm: Arc<dyn LlmClient> = Arc::new(SimSelfRepairLlm::default());
        // The LLM worker is stuck: only passes 1 and 2 run during the session.
        let r = run_with(&sc, cfg, Some(llm), |p| {
            p.run_pass1();
            p.run_pass2(usize::MAX);
        });
        check_revisions(&r.events);
        let warnings: Vec<&LiveWarning> = r.events.iter().filter_map(LiveEvent::warning).collect();
        let c = &r.report.metrics.counters;
        let segs = &r.report.segments;
        // Rules applied live to the overflowing segments.
        assert_eq!(segs[2].clean(), "je pense que le meeting est confirmé");
        assert_eq!(c.max_clean_queue, 2);
        match policy {
            SaturationPolicy::Defer => {
                assert!(matches!(
                    warnings[0],
                    LiveWarning::CleaningDeferred {
                        queue_len: 2,
                        threshold: 2
                    }
                ));
                assert_eq!(c.cleanings_deferred, 2);
                // The LLM ran at the end of the session.
                assert_eq!(segs[3].clean(), "send it to Paul");
            }
            SaturationPolicy::Disable => {
                assert!(matches!(warnings[0], LiveWarning::CleaningDisabled { .. }));
                assert_eq!(c.cleanings_disabled, 2);
                assert_eq!(segs[3].clean(), "send it to John I mean Paul");
            }
        }
        // Queued cleanings ran at the end; the queue drained → resumed.
        assert_eq!(segs[1].clean(), "rendez-vous mardi");
        assert!(
            warnings
                .iter()
                .any(|w| matches!(w, LiveWarning::CleaningResumed { .. }))
        );
    }
}

#[test]
fn segment_is_sealed_after_delay() {
    let sc = Scenario::new().say(0.4, "on doit push@en").with_tail(1.0);
    let mut cfg = balanced(SessionMode::Meeting);
    cfg.seal_after = Duration::from_secs(2);
    let clock = SimClock::new();
    let (mut p, _) = pipeline(&sc, cfg, None, &clock);
    let rx = p.events();
    drive(&mut p, &sc.chunks(20, Track::Mic), &clock, |p| {
        p.run_until_idle();
    });
    let before = rx.drain();
    let last = *segments(&before).last().unwrap();
    assert_eq!(last.state, SegmentState::Cleaned);
    let final_t = clock.now();
    clock.advance_to(final_t + Duration::from_millis(1500));
    p.tick();
    assert!(rx.drain().is_empty(), "not sealed before 2 s");
    clock.advance(Duration::from_secs(1));
    p.tick();
    let sealed = rx.drain();
    let s = segments(&sealed)[0];
    assert_eq!(s.state, SegmentState::Sealed);
    assert_eq!(s.rev, last.rev + 1);
    // Nothing else afterwards, even at the end of the session.
    p.tick();
    let report = p.finish();
    assert!(segments(&rx.drain()).is_empty());
    assert_eq!(report.segments[0].rev, s.rev);
    assert!(report.metrics.logs[0].sealed_ms.is_some());
}

#[test]
fn erase_command_signals_previous_injection() {
    let sc = Scenario::new()
        .say(0.4, "réserve la salle B")
        .say(3.5, "efface ça");
    let r = run(
        &sc,
        LiveConfig::preset(LatencyPreset::Instant, SessionMode::Dictation),
        None,
    );
    let erase: Vec<u64> = r
        .events
        .iter()
        .filter_map(|e| match e {
            LiveEvent::ErasePreviousInjection { segment_id, .. } => Some(*segment_id),
            _ => None,
        })
        .collect();
    assert_eq!(erase, [2]);
    assert_eq!(r.report.segments[1].clean(), "");
}

#[test]
fn partials_jsonl_follows_the_bench_schema() {
    let sc = Scenario::demo();
    let r = run(
        &sc,
        balanced(SessionMode::Meeting),
        Some(Arc::new(SimSelfRepairLlm::default())),
    );
    let jsonl = r.report.metrics.to_partials_jsonl();
    let mut finals: BTreeMap<String, usize> = BTreeMap::new();
    let mut metas = 0;
    for line in jsonl.lines() {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        let utt = v["utt"].as_str().unwrap().to_string();
        assert!(utt.starts_with("live_"));
        if v["type"] == "meta" {
            metas += 1;
            assert_eq!(v["preset"], "balanced");
            assert!(v["speech_end_ms"].as_f64().unwrap() > v["speech_start_ms"].as_f64().unwrap());
            continue;
        }
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        for k in &keys {
            assert!(
                ["type", "utt", "t_ms", "words", "stable_len", "final"].contains(k),
                "{k}"
            );
        }
        let n = v["words"].as_array().unwrap().len() as u64;
        assert!(v["stable_len"].as_u64().unwrap() <= n);
        if v["final"] == true {
            *finals.entry(utt).or_default() += 1;
        }
    }
    assert_eq!(metas, 4);
    assert_eq!(finals.len(), 4);
    assert!(finals.values().all(|&n| n == 1));
    // Reference ids match the utterance ids.
    assert!(sc.reference_jsonl().contains(r#""id":"live_0004""#));
}

/// Pass-2 engine blocked until the test releases it.
struct GatedAsr {
    inner: ScriptedAsr,
    gate: Mutex<Receiver<()>>,
}

impl AsrEngine for GatedAsr {
    fn info(&self) -> EngineInfo {
        self.inner.info()
    }
    fn transcribe(&self, samples: &[f32], t0: f64, opts: &AsrOptions) -> Result<AsrOutput> {
        let gate = self.gate.lock().unwrap();
        let _ = gate.recv_timeout(Duration::from_secs(10));
        self.inner.transcribe(samples, t0, opts)
    }
}

#[test]
fn threaded_pipeline_never_blocks_the_audio_thread() {
    let sc = Scenario::demo();
    let cfg = balanced(SessionMode::Meeting);
    let (tx, rx) = channel();
    let engines = LiveEngines {
        streaming: Box::new(sc.streaming_asr()),
        vad: Box::new(EnergyVad::new(cfg.vad_config())),
        asr: Arc::new(GatedAsr {
            inner: sc.batch_asr(),
            gate: Mutex::new(rx),
        }),
        cleaner: cleaner(Some(Arc::new(SimSelfRepairLlm::default())), cfg.mode),
    };
    let p = LivePipeline::new(
        cfg,
        engines,
        Arc::new(SystemClock::new()),
        Scheduling::Threaded,
    );
    let events = p.events();
    // The audio thread pushes the whole session while pass 2 is blocked.
    let sink = p.audio_sink();
    let mut chunk_sink = sink.into_chunk_sink();
    for c in sc.chunks(20, Track::Mic) {
        chunk_sink(c);
    }
    // Partials keep flowing although no final could be produced.
    let first = events.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(first.segment().unwrap().state, SegmentState::Provisional);
    for _ in 0..4 {
        tx.send(()).unwrap();
    }
    let report = p.finish();
    let mut view = TranscriptView::new();
    view.apply(&first);
    while let Some(ev) = events.recv_timeout(Duration::from_secs(1)) {
        view.apply(&ev);
    }
    assert_eq!(report.segments.len(), 4);
    assert!(
        report
            .segments
            .iter()
            .all(|s| s.state == SegmentState::Sealed)
    );
    assert_eq!(
        view.text(true),
        "on doit push la feature avant la deadline\nrendez-vous mardi\n\
         je pense que le meeting est confirmé\nsend it to Paul"
    );
}

/// One word per complete 400 ms of voiced audio (20 ms frames above an
/// energy threshold), timed from `t0`. Shared by the timing fakes below.
fn voiced_words(samples: &[f32], t0: f64, prefix: &str) -> Vec<Word> {
    const FRAME: usize = ENGINE_SAMPLE_RATE as usize / 50;
    let sr = f64::from(ENGINE_SAMPLE_RATE);
    let mut words = Vec::new();
    let mut run_start: Option<usize> = None;
    let mut emitted = 0;
    let frames = samples.len() / FRAME;
    for f in 0..=frames {
        let voiced = f < frames && {
            let frame = &samples[f * FRAME..(f + 1) * FRAME];
            frame.iter().map(|x| x * x).sum::<f32>() / FRAME as f32 > 0.02 * 0.02
        };
        match (voiced, run_start) {
            (true, None) => {
                run_start = Some(f);
                emitted = 0;
            }
            (true, Some(start)) => {
                // 20 frames = 400 ms.
                if (f + 1 - start) / 20 > emitted {
                    let w0 = t0 + ((start + emitted * 20) * FRAME) as f64 / sr;
                    words.push(Word::new(format!("{prefix}{}", words.len()), w0, w0 + 0.35));
                    emitted += 1;
                }
            }
            (false, _) => run_start = None,
        }
    }
    words
}

/// Streaming fake that follows the timing rule strictly: its word times
/// restart at 0 after every `reset`.
#[derive(Default)]
struct ZeroBasedStreaming {
    audio: Vec<f32>,
    last_len: usize,
}

impl StreamingAsr for ZeroBasedStreaming {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            model_id: "zero-based".into(),
            languages: vec![Lang::Fr],
            code_switching: false,
            streaming: true,
        }
    }
    fn push_audio(&mut self, samples: &[f32]) -> Result<Option<Hypothesis>> {
        self.audio.extend_from_slice(samples);
        let words = voiced_words(&self.audio, 0.0, "p");
        if words.len() == self.last_len {
            return Ok(None);
        }
        self.last_len = words.len();
        Ok(Some(Hypothesis {
            stable_len: words.len().saturating_sub(1),
            words,
        }))
    }
    fn finish_utterance(&mut self) -> Result<Hypothesis> {
        let words = voiced_words(&self.audio, 0.0, "p");
        Ok(Hypothesis {
            stable_len: words.len(),
            words,
        })
    }
    fn reset(&mut self) {
        self.audio.clear();
        self.last_len = 0;
    }
}

/// Pass-2 fake: words of the voiced audio of the window, in stream time
/// (batch engines receive `t0`). Calls after the first `ok_calls` fail.
struct VoicedAsr {
    calls: Mutex<usize>,
    ok_calls: usize,
}

impl AsrEngine for VoicedAsr {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            model_id: "voiced".into(),
            languages: vec![Lang::Fr],
            code_switching: false,
            streaming: false,
        }
    }
    fn transcribe(&self, samples: &[f32], t0: f64, _opts: &AsrOptions) -> Result<AsrOutput> {
        let mut calls = self.calls.lock().unwrap();
        *calls += 1;
        if *calls > self.ok_calls {
            return Err(ta_core::Error::Inference("boom".into()));
        }
        Ok(AsrOutput {
            words: voiced_words(samples, t0, "f"),
            detected_lang: Some(Lang::Fr),
            avg_confidence: Some(0.9),
        })
    }
}

/// Tone during `spans` (seconds), silence elsewhere, 20 ms chunks.
fn tone_chunks(spans: &[(f64, f64)], total_s: f64) -> Vec<AudioChunk> {
    let sr = f64::from(ENGINE_SAMPLE_RATE);
    let mut audio = vec![0.0f32; (total_s * sr) as usize];
    for &(a, b) in spans {
        let span = &mut audio[(a * sr) as usize..(b * sr) as usize];
        for (i, s) in span.iter_mut().enumerate() {
            *s = 0.3 * (i as f32 * 0.1).sin();
        }
    }
    audio
        .chunks(ENGINE_SAMPLE_RATE as usize / 50)
        .enumerate()
        .map(|(i, c)| AudioChunk {
            track: Track::Mic,
            sample_rate: ENGINE_SAMPLE_RATE,
            t0: i as f64 * 0.02,
            samples: c.to_vec(),
        })
        .collect()
}

fn run_timing(ok_calls: usize) -> (Vec<LiveEvent>, LiveReport) {
    let cfg = balanced(SessionMode::Meeting);
    let engines = LiveEngines {
        streaming: Box::new(ZeroBasedStreaming::default()),
        vad: Box::new(EnergyVad::new(cfg.vad_config())),
        asr: Arc::new(VoicedAsr {
            calls: Mutex::new(0),
            ok_calls,
        }),
        cleaner: cleaner(None, cfg.mode),
    };
    let clock = SimClock::new();
    let mut p = LivePipeline::new(cfg, engines, Arc::new(clock.clone()), Scheduling::Manual);
    let rx = p.events();
    let mut events = Vec::new();
    let chunks = tone_chunks(&[(0.5, 1.7), (4.0, 5.2)], 6.8);
    drive(&mut p, &chunks, &clock, |p| {
        p.run_until_idle();
        events.extend(rx.drain());
    });
    let report = p.finish();
    events.extend(rx.drain());
    (events, report)
}

fn assert_within(s: &Segment, lo: f64, hi: f64) {
    for w in &s.words {
        assert!(
            w.t0 >= lo && w.t1 <= hi,
            "segment {} rev {} ({:?}): word {} at {:.2}-{:.2} outside {lo}-{hi}",
            s.id,
            s.rev,
            s.state,
            w.text,
            w.t0,
            w.t1
        );
    }
}

#[test]
fn streaming_times_are_shifted_to_stream_time() {
    let (events, report) = run_timing(usize::MAX);
    check_revisions(&events);
    let provisional: Vec<&Segment> = segments(&events)
        .into_iter()
        .filter(|s| s.state == SegmentState::Provisional)
        .collect();
    assert!(provisional.iter().any(|s| s.id == 2 && !s.words.is_empty()));
    for s in &provisional {
        match s.id {
            1 => assert_within(s, 0.45, 1.8),
            2 => assert_within(s, 3.95, 5.3),
            id => panic!("unexpected segment {id}"),
        }
    }
    // Pass 2 (stream time by contract) lands on the same utterances.
    let segs = &report.segments;
    assert_eq!(segs.len(), 2);
    assert_within(&segs[0], 0.45, 1.8);
    assert_within(&segs[1], 3.95, 5.3);
    assert_eq!(texts(&segs[1]), ["f0", "f1", "f2"]);
    assert!(segs[0].t1().unwrap() < segs[1].t0().unwrap());
    // Pass 1 and pass 2 agree on where utterance 2 starts.
    let p1 = provisional.iter().rfind(|s| s.id == 2).unwrap();
    assert!((p1.t0().unwrap() - segs[1].t0().unwrap()).abs() < 0.05);
}

#[test]
fn pass1_fallback_keeps_stream_time() {
    // Pass 2 fails from the second utterance on: its final verbatim falls
    // back to the pass-1 words, which must be in stream time.
    let (events, report) = run_timing(1);
    check_revisions(&events);
    let segs = &report.segments;
    assert_eq!(segs.len(), 2);
    assert_eq!(texts(&segs[0]), ["f0", "f1", "f2"]);
    assert_eq!(texts(&segs[1]), ["p0", "p1", "p2"]);
    assert_within(&segs[1], 3.95, 5.3);
    assert!(
        events
            .iter()
            .any(|e| matches!(e.warning(), Some(LiveWarning::EngineError { pass: 2, .. })))
    );
}
