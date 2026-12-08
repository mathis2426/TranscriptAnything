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
use crate::vad::{Vad, VadConfig, VadEvent};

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

/// Energy-based VAD: speech when the RMS of a 30 ms frame exceeds a level.
/// Good enough for synthetic test signals (tones vs zeros).
pub struct EnergyVad {
    pub config: VadConfig,
    pub rms_threshold: f32,
    frame: Vec<f32>,
    samples_seen: u64,
    in_speech: bool,
    speech_start: f64,
    last_voice: f64,
}

impl EnergyVad {
    const FRAME: usize = (ENGINE_SAMPLE_RATE as usize * 30) / 1000;

    pub fn new(config: VadConfig) -> Self {
        Self {
            config,
            rms_threshold: 0.02,
            frame: Vec::with_capacity(Self::FRAME),
            samples_seen: 0,
            in_speech: false,
            speech_start: 0.0,
            last_voice: 0.0,
        }
    }

    fn now(&self) -> f64 {
        self.samples_seen as f64 / f64::from(ENGINE_SAMPLE_RATE)
    }
}

impl Vad for EnergyVad {
    fn push(&mut self, samples: &[f32]) -> Result<Vec<VadEvent>> {
        let mut events = Vec::new();
        for &s in samples {
            self.frame.push(s);
            self.samples_seen += 1;
            if self.frame.len() < Self::FRAME {
                continue;
            }
            let rms =
                (self.frame.iter().map(|x| x * x).sum::<f32>() / self.frame.len() as f32).sqrt();
            self.frame.clear();
            let t = self.now();
            if rms >= self.rms_threshold {
                if !self.in_speech {
                    self.in_speech = true;
                    self.speech_start = t - 0.03;
                }
                self.last_voice = t;
            } else if self.in_speech
                && (t - self.last_voice) * 1000.0 >= f64::from(self.config.end_silence_ms)
            {
                self.in_speech = false;
                if (self.last_voice - self.speech_start) * 1000.0
                    >= f64::from(self.config.min_speech_ms)
                {
                    events.push(VadEvent::SpeechStart {
                        t: self.speech_start,
                    });
                    events.push(VadEvent::SpeechEnd { t: self.last_voice });
                }
            }
        }
        Ok(events)
    }

    fn flush(&mut self) -> Vec<VadEvent> {
        if !self.in_speech {
            return Vec::new();
        }
        self.in_speech = false;
        vec![
            VadEvent::SpeechStart {
                t: self.speech_start,
            },
            VadEvent::SpeechEnd { t: self.last_voice },
        ]
    }

    fn reset(&mut self) {
        *self = Self::new(self.config);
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
    fn energy_vad_cuts_utterances() {
        let sr = ENGINE_SAMPLE_RATE as usize;
        let tone: Vec<f32> = (0..sr).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
        let silence = vec![0.0; sr];
        let mut vad = EnergyVad::new(VadConfig::default());
        let mut events = vad.push(&tone).unwrap();
        events.extend(vad.push(&silence).unwrap());
        events.extend(vad.push(&tone).unwrap());
        events.extend(vad.flush());
        let ends = events
            .iter()
            .filter(|e| matches!(e, VadEvent::SpeechEnd { .. }))
            .count();
        assert_eq!(ends, 2);
        if let VadEvent::SpeechEnd { t } = events[1] {
            assert!(
                (t - 1.0).abs() < 0.05,
                "first utterance ends near 1 s, got {t}"
            );
        }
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
