//! Fake engines for tests and for crates developed before the real engines.
//! Enabled with the `testing` feature.

use std::sync::Mutex;

use crate::Result;
use crate::asr::{AsrEngine, AsrOptions, AsrOutput, EngineInfo, Hypothesis, StreamingAsr};
use crate::audio::ENGINE_SAMPLE_RATE;
use crate::diarize::{DiarizeOptions, Diarizer, SpeakerTurn};
use crate::lang::Lang;
use crate::llm::{LlmClient, LlmRequest};
use crate::transcript::{SpeakerId, Word};

fn fake_info(streaming: bool) -> EngineInfo {
    EngineInfo {
        model_id: "fake".into(),
        languages: vec![Lang::Fr, Lang::En],
        code_switching: true,
        streaming,
    }
}

/// Spreads `script` words evenly over the audio duration.
fn timed_words(script: &[&str], t0: f64, duration: f64) -> Vec<Word> {
    let step = if script.is_empty() {
        0.0
    } else {
        duration / script.len() as f64
    };
    script
        .iter()
        .enumerate()
        .map(|(i, w)| Word::new(*w, t0 + step * i as f64, t0 + step * (i + 1) as f64))
        .collect()
}

/// Batch engine that always returns the same words.
pub struct FakeAsr {
    pub script: Vec<&'static str>,
}

impl AsrEngine for FakeAsr {
    fn info(&self) -> EngineInfo {
        fake_info(false)
    }
    fn transcribe(&self, samples: &[f32], t0: f64, _opts: &AsrOptions) -> Result<AsrOutput> {
        let duration = samples.len() as f64 / f64::from(ENGINE_SAMPLE_RATE);
        Ok(AsrOutput {
            words: timed_words(&self.script, t0, duration),
            detected_lang: Some(Lang::Fr),
            avg_confidence: Some(0.97),
        })
    }
}

/// Streaming engine that reveals one more word of `script` per push, with the
/// last word unstable.
pub struct FakeStreamingAsr {
    pub script: Vec<&'static str>,
    revealed: usize,
}

impl FakeStreamingAsr {
    pub fn new(script: Vec<&'static str>) -> Self {
        Self {
            script,
            revealed: 0,
        }
    }
    fn hypothesis(&self) -> Hypothesis {
        let words = timed_words(
            &self.script[..self.revealed],
            0.0,
            self.revealed as f64 * 0.4,
        );
        Hypothesis {
            stable_len: self.revealed.saturating_sub(1),
            words,
        }
    }
}

impl StreamingAsr for FakeStreamingAsr {
    fn info(&self) -> EngineInfo {
        fake_info(true)
    }
    fn push_audio(&mut self, _samples: &[f32]) -> Result<Option<Hypothesis>> {
        if self.revealed >= self.script.len() {
            return Ok(None);
        }
        self.revealed += 1;
        Ok(Some(self.hypothesis()))
    }
    fn finish_utterance(&mut self) -> Result<Hypothesis> {
        self.revealed = self.script.len();
        let mut h = self.hypothesis();
        h.stable_len = h.words.len();
        Ok(h)
    }
    fn reset(&mut self) {
        self.revealed = 0;
    }
}

/// Diarizer that alternates two speakers every `turn_s` seconds.
pub struct FakeDiarizer {
    pub turn_s: f64,
}

impl Diarizer for FakeDiarizer {
    fn diarize(&self, samples: &[f32], _opts: &DiarizeOptions) -> Result<Vec<SpeakerTurn>> {
        let duration = samples.len() as f64 / f64::from(ENGINE_SAMPLE_RATE);
        let mut turns = Vec::new();
        let mut t = 0.0;
        let mut i = 0;
        while t < duration {
            let t1 = (t + self.turn_s).min(duration);
            turns.push(SpeakerTurn {
                t0: t,
                t1,
                speaker: SpeakerId(i % 2),
            });
            t = t1;
            i += 1;
        }
        Ok(turns)
    }
}

/// LLM that returns canned answers in order and records the requests.
#[derive(Default)]
pub struct FakeLlm {
    pub answers: Mutex<Vec<String>>,
    pub requests: Mutex<Vec<LlmRequest>>,
}

impl FakeLlm {
    pub fn with_answers(answers: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let mut a: Vec<String> = answers.into_iter().map(Into::into).collect();
        a.reverse();
        Self {
            answers: Mutex::new(a),
            requests: Mutex::default(),
        }
    }
}

impl LlmClient for FakeLlm {
    fn model_id(&self) -> String {
        "fake-llm".into()
    }
    fn complete(&self, req: &LlmRequest) -> Result<String> {
        self.requests.lock().unwrap().push(req.clone());
        Ok(self
            .answers
            .lock()
            .unwrap()
            .pop()
            .unwrap_or_else(|| "{}".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_streaming_reveals_words() {
        let mut s = FakeStreamingAsr::new(vec!["on", "doit", "push"]);
        let h = s.push_audio(&[]).unwrap().unwrap();
        assert_eq!(h.words.len(), 1);
        assert_eq!(h.stable_len, 0);
        let h = s.finish_utterance().unwrap();
        assert_eq!(h.stable_len, 3);
    }

    #[test]
    fn fake_llm_returns_answers_in_order() {
        let llm = FakeLlm::with_answers([r#"{"a":1}"#, r#"{"a":2}"#]);
        let req = LlmRequest {
            messages: vec![],
            json_schema: None,
            temperature: 0.0,
            max_tokens: 8,
        };
        assert_eq!(llm.complete_json(&req).unwrap()["a"], 1);
        assert_eq!(llm.complete_json(&req).unwrap()["a"], 2);
    }
}
