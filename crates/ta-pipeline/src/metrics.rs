//! Live metrics (doc 06, §1.2): TTFT, finalisation latency, revisions and
//! erased words, plus the JSONL of partials read by `python -m tabench live`
//! (`fixtures/schema/partials.schema.json`).
//!
//! Times: `t_ms` of a revision is the pipeline clock since the session start;
//! speech bounds come from the VAD (stream time). Both share the same origin
//! when the capture starts with the session (true in the simulator).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use serde::Serialize;
use serde_json::json;
use ta_core::transcript::{Segment, SegmentState};

use crate::stabilize::{lcp, norm};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PartialRecord {
    pub t_ms: f64,
    pub words: Vec<String>,
    pub stable_len: usize,
    pub is_final: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct UtteranceLog {
    pub segment_id: u64,
    pub speech_start_ms: Option<f64>,
    pub speech_end_ms: Option<f64>,
    pub forced_cut: bool,
    /// Provisional revisions and the final one (pass 2), as emitted.
    pub partials: Vec<PartialRecord>,
    pub cleaned_ms: Option<f64>,
    pub sealed_ms: Option<f64>,
    pub llm_deferred: bool,
}

/// Utterance id used in the bench files: `live_0001` for segment 1 (matches
/// the `<domain>_<NNNN>` pattern of `reference.schema.json`).
pub fn utt_id(segment_id: u64) -> String {
    format!("live_{segment_id:04}")
}

impl UtteranceLog {
    pub fn utt_id(&self) -> String {
        utt_id(self.segment_id)
    }
}

/// Counters updated by the pipeline.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Counters {
    /// Provisional updates refused because the segment was already final.
    pub stale_partials_ignored: u64,
    /// Pass-2/3 results refused (segment sealed or verbatim changed).
    pub stale_results_ignored: u64,
    /// Segments whose LLM cleaning was deferred to the end of the session.
    pub cleanings_deferred: u64,
    /// Segments cleaned by rules only because of saturation (policy Disable).
    pub cleanings_disabled: u64,
    pub llm_calls: u64,
    pub warnings: u64,
    pub max_clean_queue: usize,
    pub max_pass2_queue: usize,
}

#[derive(Debug, Default)]
pub(crate) struct MetricsRecorder {
    pub utts: BTreeMap<u64, UtteranceLog>,
    pub counters: Counters,
}

impl MetricsRecorder {
    fn utt(&mut self, id: u64) -> &mut UtteranceLog {
        self.utts.entry(id).or_insert_with(|| UtteranceLog {
            segment_id: id,
            ..UtteranceLog::default()
        })
    }

    pub fn on_cut(&mut self, id: u64, start_s: f64, end_s: f64, forced: bool) {
        let u = self.utt(id);
        u.speech_start_ms = Some(start_s * 1000.0);
        u.speech_end_ms = Some(end_s * 1000.0);
        u.forced_cut = forced;
    }

    pub fn on_revision(&mut self, seg: &Segment, t_ms: f64) {
        let u = self.utt(seg.id);
        match seg.state {
            SegmentState::Provisional | SegmentState::Final => u.partials.push(PartialRecord {
                t_ms,
                words: seg.words.iter().map(|w| w.text.clone()).collect(),
                stable_len: seg.stable_len.min(seg.words.len()),
                is_final: seg.state == SegmentState::Final,
            }),
            SegmentState::Cleaned => {
                u.cleaned_ms.get_or_insert(t_ms);
            }
            SegmentState::Sealed => {
                u.sealed_ms.get_or_insert(t_ms);
            }
        }
    }

    pub fn snapshot(&self, preset: Option<String>, engine: String) -> LiveMetrics {
        let logs: Vec<UtteranceLog> = self
            .utts
            .values()
            .filter(|u| u.partials.iter().any(|p| p.is_final && !p.words.is_empty()))
            .cloned()
            .collect();
        let utterances: Vec<UtteranceMetrics> = logs.iter().map(utterance_metrics).collect();
        let ttft = Stats::of(utterances.iter().filter_map(|u| u.ttft_ms));
        let finalization = Stats::of(utterances.iter().filter_map(|u| u.finalization_ms));
        let cleaning = Stats::of(utterances.iter().filter_map(|u| u.cleaning_ms));
        let erased_words = utterances.iter().map(|u| u.erased_words).sum::<u32>();
        let final_words = utterances.iter().map(|u| u.final_words).sum::<usize>();
        let revision_events = utterances.iter().map(|u| u.revision_events).sum();
        let provisional_events = utterances.iter().map(|u| u.provisional_events).sum();
        LiveMetrics {
            preset,
            engine,
            ttft,
            finalization,
            cleaning,
            erased_words,
            final_words,
            erasure: f64::from(erased_words) / final_words.max(1) as f64,
            revision_events,
            provisional_events,
            counters: self.counters.clone(),
            utterances,
            logs,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Stats {
    pub n: usize,
    pub mean: Option<f64>,
    pub p50: Option<f64>,
    pub p90: Option<f64>,
    pub max: Option<f64>,
}

impl Stats {
    /// Mean and nearest-rank percentiles (same definition as `tabench`).
    pub fn of(values: impl Iterator<Item = f64>) -> Self {
        let mut v: Vec<f64> = values.collect();
        if v.is_empty() {
            return Self::default();
        }
        v.sort_by(f64::total_cmp);
        let rank = |q: f64| v[((q * v.len() as f64).ceil() as usize).clamp(1, v.len()) - 1];
        Self {
            n: v.len(),
            mean: Some(v.iter().sum::<f64>() / v.len() as f64),
            p50: Some(rank(0.5)),
            p90: Some(rank(0.9)),
            max: v.last().copied(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UtteranceMetrics {
    pub segment_id: u64,
    /// First non-empty partial − speech start.
    pub ttft_ms: Option<f64>,
    /// Final (pass 2) − speech end.
    pub finalization_ms: Option<f64>,
    /// Cleaned − final.
    pub cleaning_ms: Option<f64>,
    /// Transitions that erased at least one word (final included).
    pub revision_events: u32,
    /// Σ len(p) − LCP(p, q) over transitions (final included).
    pub erased_words: u32,
    pub provisional_events: u32,
    pub final_words: usize,
    pub forced_cut: bool,
    pub llm_deferred: bool,
}

fn utterance_metrics(u: &UtteranceLog) -> UtteranceMetrics {
    let first = u.partials.iter().find(|p| !p.words.is_empty());
    let fin = u.partials.iter().rfind(|p| p.is_final);
    let ttft_ms = first.map(|p| p.t_ms - u.speech_start_ms.unwrap_or(0.0));
    let finalization_ms = fin.and_then(|f| u.speech_end_ms.map(|e| f.t_ms - e));
    let cleaning_ms = fin.and_then(|f| u.cleaned_ms.map(|c| c - f.t_ms));
    let seqs: Vec<Vec<String>> = u
        .partials
        .iter()
        .map(|p| p.words.iter().map(|w| norm(w)).collect())
        .collect();
    let (mut erased, mut revisions) = (0u32, 0u32);
    for pair in seqs.windows(2) {
        let e = (pair[0].len() - lcp(&pair[0], &pair[1])) as u32;
        erased += e;
        revisions += u32::from(e > 0);
    }
    UtteranceMetrics {
        segment_id: u.segment_id,
        ttft_ms,
        finalization_ms,
        cleaning_ms,
        revision_events: revisions,
        erased_words: erased,
        provisional_events: u.partials.iter().filter(|p| !p.is_final).count() as u32,
        final_words: fin.map_or(0, |f| f.words.len()),
        forced_cut: u.forced_cut,
        llm_deferred: u.llm_deferred,
    }
}

/// Snapshot of the live metrics of a session.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LiveMetrics {
    pub preset: Option<String>,
    pub engine: String,
    pub ttft: Stats,
    pub finalization: Stats,
    pub cleaning: Stats,
    pub erased_words: u32,
    pub final_words: usize,
    /// Erased words / final words.
    pub erasure: f64,
    pub revision_events: u32,
    pub provisional_events: u32,
    pub counters: Counters,
    pub utterances: Vec<UtteranceMetrics>,
    #[serde(skip)]
    pub logs: Vec<UtteranceLog>,
}

impl LiveMetrics {
    /// JSONL of partials (`fixtures/schema/partials.schema.json`): one meta
    /// line per utterance, then its partials, the pass-2 one with `final`.
    pub fn to_partials_jsonl(&self) -> String {
        let mut out = String::new();
        for u in &self.logs {
            let utt = u.utt_id();
            let mut meta = json!({ "type": "meta", "utt": utt, "engine": self.engine });
            if let Some(s) = u.speech_start_ms {
                meta["speech_start_ms"] = json!(round(s.max(0.0)));
            }
            if let Some(e) = u.speech_end_ms {
                meta["speech_end_ms"] = json!(round(e.max(0.0)));
            }
            if let Some(p) = &self.preset {
                meta["preset"] = json!(p);
            }
            let _ = writeln!(out, "{meta}");
            for p in &u.partials {
                let mut line = json!({
                    "type": "partial",
                    "utt": utt,
                    "t_ms": round(p.t_ms),
                    "words": p.words,
                    "stable_len": p.stable_len,
                });
                if p.is_final {
                    line["final"] = json!(true);
                }
                let _ = writeln!(out, "{line}");
            }
        }
        out
    }

    pub fn write_partials_jsonl(&self, path: impl AsRef<Path>) -> std::io::Result<()> {
        std::fs::write(path, self.to_partials_jsonl())
    }

    /// Short human-readable summary.
    pub fn summary(&self) -> String {
        let f = |v: Option<f64>| v.map_or("-".to_string(), |x| format!("{x:.0}"));
        let c = &self.counters;
        format!(
            "utterances: {n}\n\
             TTFT ms          mean {} p50 {} p90 {} max {}\n\
             finalisation ms  mean {} p50 {} p90 {} max {}\n\
             cleaning ms      mean {} p90 {}\n\
             provisional revisions: {} | revisions with erasure: {} | erased words: {} / {} final ({:.1} %)\n\
             LLM calls: {} | cleanings deferred: {} | disabled: {} | stale ignored: {} partials, {} results | warnings: {} | max clean queue: {}",
            f(self.ttft.mean),
            f(self.ttft.p50),
            f(self.ttft.p90),
            f(self.ttft.max),
            f(self.finalization.mean),
            f(self.finalization.p50),
            f(self.finalization.p90),
            f(self.finalization.max),
            f(self.cleaning.mean),
            f(self.cleaning.p90),
            self.provisional_events,
            self.revision_events,
            self.erased_words,
            self.final_words,
            self.erasure * 100.0,
            c.llm_calls,
            c.cleanings_deferred,
            c.cleanings_disabled,
            c.stale_partials_ignored,
            c.stale_results_ignored,
            c.warnings,
            c.max_clean_queue,
            n = self.utterances.len(),
        )
    }
}

fn round(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(t: f64, w: &[&str], s: usize, fin: bool) -> PartialRecord {
        PartialRecord {
            t_ms: t,
            words: w.iter().map(|x| x.to_string()).collect(),
            stable_len: s,
            is_final: fin,
        }
    }

    #[test]
    fn erasure_and_latencies_follow_tabench_definitions() {
        // Same numbers as fixtures/examples/live_demo (utterance lv_0001).
        let u = UtteranceLog {
            segment_id: 1,
            speech_start_ms: Some(0.0),
            speech_end_ms: Some(2000.0),
            partials: vec![
                rec(400.0, &["on"], 0, false),
                rec(800.0, &["on", "doit", "pousser"], 1, false),
                rec(1200.0, &["on", "doit", "push", "la"], 2, false),
                rec(1600.0, &["on", "doit", "push", "la", "fiture"], 4, false),
                rec(
                    2600.0,
                    &[
                        "On",
                        "doit",
                        "push",
                        "la",
                        "feature",
                        "avant",
                        "la",
                        "deadline.",
                    ],
                    8,
                    true,
                ),
            ],
            ..UtteranceLog::default()
        };
        let m = utterance_metrics(&u);
        assert_eq!(m.ttft_ms, Some(400.0));
        assert_eq!(m.finalization_ms, Some(600.0));
        assert_eq!(m.erased_words, 2);
        assert_eq!(m.revision_events, 2);
        assert_eq!(m.final_words, 8);
    }

    #[test]
    fn nearest_rank_percentiles() {
        let s = Stats::of([300.0, 100.0, 200.0, 400.0].into_iter());
        assert_eq!(s.p50, Some(200.0));
        assert_eq!(s.p90, Some(400.0));
        assert_eq!(s.mean, Some(250.0));
    }
}
