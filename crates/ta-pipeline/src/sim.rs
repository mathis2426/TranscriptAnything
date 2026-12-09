//! Scripted engines and scenarios to exercise the live pipeline without any
//! model (tests, `live_sim` example, UI development).
//!
//! A [`Scenario`] lists utterances with timed words. It produces the audio (a
//! tone during speech, silence elsewhere, so an energy VAD finds the
//! utterances), a streaming engine that reveals the words as the audio
//! advances (with provisional variants that get corrected), a batch engine
//! that returns the words of a time window, and the reference JSONL.

use std::sync::Mutex;
use std::time::Duration;

use serde_json::json;
use ta_core::Result;
use ta_core::asr::{AsrEngine, AsrOptions, AsrOutput, EngineInfo, Hypothesis, StreamingAsr};
use ta_core::audio::{AudioChunk, ENGINE_SAMPLE_RATE, Track};
use ta_core::lang::Lang;
use ta_core::llm::{LlmClient, LlmRequest, Role};
use ta_core::transcript::Word;
use ta_llm::clean::rules::fold;

use crate::clock::SimClock;
use crate::live::LivePipeline;
use crate::metrics::utt_id;

const SR: f64 = ENGINE_SAMPLE_RATE as f64;

#[derive(Debug, Clone, PartialEq)]
pub struct SimWord {
    pub word: Word,
    /// What pass 1 shows while the word is still being decoded.
    pub provisional: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SimUtterance {
    pub start_s: f64,
    pub words: Vec<SimWord>,
    pub end_s: f64,
}

/// Timed utterances.
#[derive(Debug, Clone, PartialEq)]
pub struct Scenario {
    pub utterances: Vec<SimUtterance>,
    /// Silence after the last utterance, in seconds.
    pub tail_s: f64,
    /// Duration of one word, in seconds.
    pub word_s: f64,
}

impl Default for Scenario {
    fn default() -> Self {
        Self::new()
    }
}

fn info(model_id: &str, streaming: bool) -> EngineInfo {
    EngineInfo {
        model_id: model_id.into(),
        languages: vec![Lang::Fr, Lang::En],
        code_switching: true,
        streaming,
    }
}

impl Scenario {
    pub fn new() -> Self {
        Self {
            utterances: Vec::new(),
            tail_s: 1.5,
            word_s: 0.4,
        }
    }

    /// Adds an utterance starting at `start_s`. Tokens are separated by
    /// spaces: `word`, `word@en` (language, default `fr`),
    /// `word~variant` (pass 1 first hears `variant`), e.g.
    /// `"on doit push@en~pousser la feature@en~fiture"`.
    pub fn say(mut self, start_s: f64, text: &str) -> Self {
        let words: Vec<SimWord> = text
            .split_whitespace()
            .enumerate()
            .map(|(i, tok)| {
                let (main, variant) = match tok.split_once('~') {
                    Some((m, v)) => (m, Some(v.to_string())),
                    None => (tok, None),
                };
                let (text, lang) = match main.split_once('@') {
                    Some((t, "fr")) => (t, Lang::Fr),
                    Some((t, "en")) => (t, Lang::En),
                    Some((t, l)) => (t, Lang::Other(l.into())),
                    None => (main, Lang::Fr),
                };
                let t0 = start_s + i as f64 * self.word_s;
                let mut word = Word::new(text, t0, t0 + 0.85 * self.word_s);
                word.lang = Some(lang);
                SimWord {
                    word,
                    provisional: variant,
                }
            })
            .collect();
        let end_s = start_s + words.len() as f64 * self.word_s;
        self.utterances.push(SimUtterance {
            start_s,
            words,
            end_s,
        });
        self
    }

    pub fn with_tail(mut self, tail_s: f64) -> Self {
        self.tail_s = tail_s;
        self
    }

    /// The demo used by `live_sim`: code-switching, a self-repair, fillers
    /// and an English self-repair, separated by 1.5 s of silence.
    pub fn demo() -> Self {
        Self::new()
            .say(
                0.5,
                "on doit push@en~pousser la feature@en~fiture avant la deadline@en",
            )
            .say(5.2, "rendez-vous lundi non pardon mardi")
            .say(8.7, "euh je je pense que le meeting@en~mitine est confirmé")
            .say(13.8, "send@en it@en to@en John@en I@en mean@en Paul@en")
            .with_tail(2.0)
    }

    pub fn duration_s(&self) -> f64 {
        self.utterances.iter().map(|u| u.end_s).fold(0.0, f64::max) + self.tail_s
    }

    fn all_words(&self) -> Vec<SimWord> {
        self.utterances
            .iter()
            .flat_map(|u| u.words.iter().cloned())
            .collect()
    }

    /// Mono 16 kHz audio: a 220 Hz tone (RMS ≈ 0.21) during speech.
    pub fn audio(&self) -> Vec<f32> {
        let n = (self.duration_s() * SR).round() as usize;
        let mut out = vec![0.0f32; n];
        for u in &self.utterances {
            let a = (u.start_s * SR).round() as usize;
            let b = ((u.end_s * SR).round() as usize).min(n);
            for (i, s) in out[a..b].iter_mut().enumerate() {
                *s = 0.3 * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / SR as f32).sin();
            }
        }
        out
    }

    /// The audio cut into capture chunks of `capture_ms`.
    pub fn chunks(&self, capture_ms: u32, track: Track) -> Vec<AudioChunk> {
        let audio = self.audio();
        let size = (SR as usize * capture_ms.max(1) as usize) / 1000;
        audio
            .chunks(size)
            .enumerate()
            .map(|(i, c)| AudioChunk {
                track,
                sample_rate: ENGINE_SAMPLE_RATE,
                t0: (i * size) as f64 / SR,
                samples: c.to_vec(),
            })
            .collect()
    }

    pub fn streaming_asr(&self) -> ScriptedStreamingAsr {
        ScriptedStreamingAsr::new(self.all_words())
    }

    pub fn batch_asr(&self) -> ScriptedAsr {
        ScriptedAsr::new(self.all_words().into_iter().map(|w| w.word).collect())
    }

    /// Reference JSONL (`reference.schema.json`), ids `live_0001`… in
    /// order, matching the segment ids when no utterance is cut.
    pub fn reference_jsonl(&self) -> String {
        let mut out = String::new();
        for (i, u) in self.utterances.iter().enumerate() {
            let words: Vec<_> = u
                .words
                .iter()
                .map(|w| {
                    json!({
                        "text": w.word.text,
                        "lang": w.word.lang.as_ref().map(Lang::code),
                    })
                })
                .collect();
            let line = json!({
                "id": utt_id(i as u64 + 1),
                "t0": u.start_s,
                "t1": u.end_s,
                "words": words,
            });
            out.push_str(&line.to_string());
            out.push('\n');
        }
        out
    }
}

/// Pass-1 engine following a scenario: a word appears 120 ms after it
/// starts, shows its provisional variant until 150 ms after it ends, and is
/// reported stable 200 ms after it ends. Scenario time = samples pushed since
/// creation (the scenario audio starts at stream time 0); reported word times
/// follow the `StreamingAsr` timing rule: relative to the first sample pushed
/// since the last [`StreamingAsr::reset`].
pub struct ScriptedStreamingAsr {
    words: Vec<SimWord>,
    samples: u64,
    /// `samples` at the last reset: origin of the reported times.
    base: u64,
    floor: f64,
    last: Option<Hypothesis>,
    pub heard_s: f64,
    pub settle_s: f64,
    pub stable_lag_s: f64,
}

impl ScriptedStreamingAsr {
    pub fn new(words: Vec<SimWord>) -> Self {
        Self {
            words,
            samples: 0,
            base: 0,
            floor: f64::MIN,
            last: None,
            heard_s: 0.12,
            settle_s: 0.15,
            stable_lag_s: 0.2,
        }
    }

    fn now(&self) -> f64 {
        self.samples as f64 / SR
    }

    /// Scenario word → word timed relative to the last reset.
    fn relative(&self, mut word: Word) -> Word {
        let base = self.base as f64 / SR;
        word.t0 -= base;
        word.t1 -= base;
        word
    }

    fn hypothesis(&self, now: f64) -> Hypothesis {
        let visible: Vec<&SimWord> = self
            .words
            .iter()
            .filter(|w| w.word.t0 >= self.floor && w.word.t0 + self.heard_s <= now)
            .collect();
        let words = visible
            .iter()
            .map(|w| {
                let mut word = w.word.clone();
                if now < w.word.t1 + self.settle_s
                    && let Some(v) = &w.provisional
                {
                    word.text.clone_from(v);
                }
                word.confidence = Some(0.8);
                self.relative(word)
            })
            .collect();
        let stable_len = visible
            .iter()
            .take_while(|w| w.word.t1 + self.stable_lag_s <= now)
            .count();
        Hypothesis { words, stable_len }
    }
}

impl StreamingAsr for ScriptedStreamingAsr {
    fn info(&self) -> EngineInfo {
        info("sim-streaming", true)
    }

    fn push_audio(&mut self, samples: &[f32]) -> Result<Option<Hypothesis>> {
        self.samples += samples.len() as u64;
        let h = self.hypothesis(self.now());
        if self.last.as_ref() == Some(&h) {
            return Ok(None);
        }
        self.last = Some(h.clone());
        Ok(Some(h))
    }

    fn finish_utterance(&mut self) -> Result<Hypothesis> {
        let now = self.now();
        let words: Vec<Word> = self
            .words
            .iter()
            .filter(|w| w.word.t0 >= self.floor && w.word.t0 < now)
            .map(|w| self.relative(w.word.clone()))
            .collect();
        self.floor = now;
        self.last = None;
        Ok(Hypothesis {
            stable_len: words.len(),
            words,
        })
    }

    fn reset(&mut self) {
        self.last = None;
        self.base = self.samples;
    }
}

/// Pass-2 engine: returns the scenario words whose midpoint falls in the
/// audio window, and records the options it received.
pub struct ScriptedAsr {
    words: Vec<Word>,
    pub requests: Mutex<Vec<AsrOptions>>,
}

impl ScriptedAsr {
    pub fn new(words: Vec<Word>) -> Self {
        Self {
            words,
            requests: Mutex::default(),
        }
    }
}

impl AsrEngine for ScriptedAsr {
    fn info(&self) -> EngineInfo {
        info("sim-final", false)
    }

    fn transcribe(&self, samples: &[f32], t0: f64, opts: &AsrOptions) -> Result<AsrOutput> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(opts.clone());
        let t1 = t0 + samples.len() as f64 / SR;
        let words = self
            .words
            .iter()
            .filter(|w| {
                let mid = (w.t0 + w.t1) / 2.0;
                mid >= t0 && mid < t1
            })
            .map(|w| Word {
                confidence: Some(0.95),
                ..w.clone()
            })
            .collect();
        Ok(AsrOutput {
            words,
            detected_lang: Some(Lang::Fr),
            avg_confidence: Some(0.95),
        })
    }
}

/// Heuristic stand-in for the cleaning LLM, for simulations only: it reads
/// the numbered words of the request and deletes "<word> <marker>" for the
/// first self-repair marker ("non pardon", "je veux dire", "I mean", "no
/// wait"…). Answers `{"edits":[]}` otherwise.
#[derive(Default)]
pub struct SimSelfRepairLlm {
    pub calls: Mutex<u32>,
}

const SIM_MARKERS: &[&[&str]] = &[
    &["non", "pardon"],
    &["pardon"],
    &["je", "veux", "dire"],
    &["i", "mean"],
    &["no", "wait"],
    &["sorry"],
];

/// Parses `[i]word` tokens of a cleaning request.
fn numbered_words(msg: &str) -> Vec<(usize, String)> {
    msg.split_whitespace()
        .filter_map(|tok| {
            let rest = tok.strip_prefix('[')?;
            let (idx, word) = rest.split_once(']')?;
            Some((idx.parse().ok()?, word.to_string()))
        })
        .collect()
}

impl LlmClient for SimSelfRepairLlm {
    fn model_id(&self) -> String {
        "sim-self-repair-llm".into()
    }

    fn complete(&self, req: &LlmRequest) -> Result<String> {
        *self.calls.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        let msg = req
            .messages
            .iter()
            .rfind(|m| m.role == Role::User)
            .map_or("", |m| m.content.as_str());
        let words = numbered_words(msg);
        let folded: Vec<String> = words.iter().map(|(_, w)| fold(w)).collect();
        for m in 1..folded.len() {
            for marker in SIM_MARKERS {
                let k = marker.len();
                if m + k <= folded.len()
                    && folded[m..m + k].iter().zip(*marker).all(|(a, b)| a == b)
                {
                    // The abandoned word: the closest lexical word before.
                    let Some(start) = (0..m).rev().find(|&i| !folded[i].is_empty()) else {
                        continue;
                    };
                    let (s, e) = (words[start].0, words[m + k - 1].0 + 1);
                    return Ok(format!(
                        r#"{{"edits":[{{"op":"delete","span":{{"start":{s},"end":{e}}},"reason":"self_repair"}}]}}"#
                    ));
                }
            }
        }
        Ok(r#"{"edits":[]}"#.into())
    }
}

/// Wraps an engine and advances a [`SimClock`] by `cost` on every call
/// (inference time in a simulation).
pub struct SimCost<T> {
    pub inner: T,
    pub clock: SimClock,
    pub cost: Duration,
}

impl<T> SimCost<T> {
    pub fn new(inner: T, clock: SimClock, cost: Duration) -> Self {
        Self { inner, clock, cost }
    }
}

impl<T: AsrEngine> AsrEngine for SimCost<T> {
    fn info(&self) -> EngineInfo {
        self.inner.info()
    }
    fn transcribe(&self, samples: &[f32], t0: f64, opts: &AsrOptions) -> Result<AsrOutput> {
        self.clock.advance(self.cost);
        self.inner.transcribe(samples, t0, opts)
    }
}

impl<T: StreamingAsr> StreamingAsr for SimCost<T> {
    fn info(&self) -> EngineInfo {
        self.inner.info()
    }
    fn push_audio(&mut self, samples: &[f32]) -> Result<Option<Hypothesis>> {
        self.clock.advance(self.cost);
        self.inner.push_audio(samples)
    }
    fn finish_utterance(&mut self) -> Result<Hypothesis> {
        self.inner.finish_utterance()
    }
    fn reset(&mut self) {
        self.inner.reset();
    }
}

impl<T: LlmClient> LlmClient for SimCost<T> {
    fn model_id(&self) -> String {
        self.inner.model_id()
    }
    fn complete(&self, req: &LlmRequest) -> Result<String> {
        self.clock.advance(self.cost);
        self.inner.complete(req)
    }
}

/// Feeds `chunks` in simulated real time: before each chunk the clock is
/// moved to the end of the chunk (unless processing already went past it),
/// then `step` runs (typically [`LivePipeline::run_until_idle`]).
pub fn drive(
    pipeline: &mut LivePipeline,
    chunks: &[AudioChunk],
    clock: &SimClock,
    mut step: impl FnMut(&mut LivePipeline),
) {
    for c in chunks {
        clock.advance_to(Duration::from_secs_f64(c.t0 + c.duration()));
        pipeline.push_audio(c.clone());
        step(pipeline);
    }
}

#[cfg(test)]
mod tests {
    use ta_core::llm::Message;

    use super::*;

    #[test]
    fn scripted_streaming_reveals_and_corrects() {
        let sc = Scenario::new().say(0.0, "on doit push@en~pousser");
        let mut asr = sc.streaming_asr();
        let block = vec![0.0; 1600]; // 100 ms
        let mut seen = Vec::new();
        for _ in 0..15 {
            if let Some(h) = asr.push_audio(&block).unwrap() {
                seen.push(
                    h.words
                        .iter()
                        .map(|w| w.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
        }
        assert!(seen.contains(&"on doit pousser".to_string()), "{seen:?}");
        assert_eq!(seen.last().unwrap(), "on doit push");
        let h = asr.finish_utterance().unwrap();
        assert_eq!(h.stable_len, 3);
        assert_eq!(h.words[2].lang, Some(Lang::En));
    }

    #[test]
    fn sim_llm_deletes_self_repairs() {
        let llm = SimSelfRepairLlm::default();
        let req = |words: &str| LlmRequest {
            messages: vec![Message::user(format!("Mots :\n{words}"))],
            json_schema: None,
            temperature: 0.0,
            max_tokens: 64,
        };
        let a = llm
            .complete(&req("[0]rendez-vous [1]lundi [2]non [3]pardon [4]mardi"))
            .unwrap();
        assert!(a.contains(r#""start":1,"end":4"#), "{a}");
        let a = llm.complete(&req("[0]je [1]ne [2]veux [3]pas")).unwrap();
        assert_eq!(a, r#"{"edits":[]}"#);
    }

    #[test]
    fn audio_has_tone_only_during_speech() {
        let sc = Scenario::new().say(1.0, "a b").with_tail(0.5);
        let audio = sc.audio();
        assert_eq!(audio.len(), (2.3 * SR) as usize);
        assert!(audio[..16000].iter().all(|&s| s == 0.0));
        assert!(audio[16000..28800].iter().any(|&s| s.abs() > 0.2));
    }
}
