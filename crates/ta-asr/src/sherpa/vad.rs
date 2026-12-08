//! Silero VAD v6 through sherpa-onnx (ADR-004).

use sherpa_onnx::{SileroVadModelConfig, VadModelConfig, VoiceActivityDetector};
use ta_core::audio::ENGINE_SAMPLE_RATE;
use ta_core::vad::{Vad, VadConfig, VadEvent};
use ta_core::{Error, Result};

use super::{num_threads, provider};
use crate::registry::{EngineRequest, ModelFiles};
use crate::vad_events::{SampleSegment, VadEventTracker};

/// Silero window at 16 kHz (fixed by the model).
const WINDOW: i32 = 512;

/// Settings not covered by [`VadConfig`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SileroOptions {
    /// Longer speech is split by the VAD (seconds). The live pipeline also
    /// forces cuts per latency preset (`LiveParams`).
    pub max_speech_s: f32,
    /// Speech kept by the detector before it is read, in seconds.
    pub buffer_s: f32,
}

impl Default for SileroOptions {
    fn default() -> Self {
        Self {
            max_speech_s: 30.0,
            buffer_s: 60.0,
        }
    }
}

/// [`Vad`] on sherpa-onnx's Silero implementation.
pub struct SileroVad {
    vad: VoiceActivityDetector,
    tracker: VadEventTracker,
    samples_seen: u64,
}

impl SileroVad {
    pub fn new(
        files: &ModelFiles,
        req: &EngineRequest,
        config: VadConfig,
        options: SileroOptions,
    ) -> Result<Self> {
        let model = files.require_str("model")?;
        let vad_config = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(model),
                threshold: config.threshold,
                min_silence_duration: config.end_silence_ms as f32 / 1000.0,
                min_speech_duration: config.min_speech_ms as f32 / 1000.0,
                window_size: WINDOW,
                max_speech_duration: options.max_speech_s,
            },
            sample_rate: ENGINE_SAMPLE_RATE as i32,
            num_threads: num_threads(&req.options).min(2),
            // Silero is tiny: always on the CPU.
            provider: Some(provider(&ta_core::placement::LaunchPlacement::default()).into()),
            ..VadModelConfig::default()
        };
        let vad =
            VoiceActivityDetector::create(&vad_config, options.buffer_s).ok_or_else(|| {
                Error::ModelUnavailable(format!(
                    "silero-vad-v6: sherpa-onnx could not load {}",
                    files.dir.display()
                ))
            })?;
        // Detection needs `min_speech` of speech plus about one window.
        let delay = f64::from(config.min_speech_ms) / 1000.0
            + f64::from(WINDOW) / f64::from(ENGINE_SAMPLE_RATE);
        Ok(Self {
            vad,
            tracker: VadEventTracker::new(ENGINE_SAMPLE_RATE, delay),
            samples_seen: 0,
        })
    }

    fn pop_segments(&self) -> Vec<SampleSegment> {
        let mut out = Vec::new();
        while let Some(seg) = self.vad.front() {
            out.push(SampleSegment {
                start: u64::try_from(seg.start()).unwrap_or(0),
                len: u64::try_from(seg.n()).unwrap_or(0),
            });
            self.vad.pop();
        }
        out
    }
}

impl Vad for SileroVad {
    fn push(&mut self, samples: &[f32]) -> Result<Vec<VadEvent>> {
        if samples.is_empty() {
            return Ok(Vec::new());
        }
        self.vad.accept_waveform(samples);
        self.samples_seen += samples.len() as u64;
        let segments = self.pop_segments();
        Ok(self
            .tracker
            .observe(&segments, self.vad.detected(), self.samples_seen))
    }

    fn flush(&mut self) -> Vec<VadEvent> {
        self.vad.flush();
        let segments = self.pop_segments();
        self.tracker.finish(&segments, self.samples_seen)
    }

    fn reset(&mut self) {
        self.vad.reset();
        self.vad.clear();
        self.tracker.reset();
        self.samples_seen = 0;
    }
}
