//! Turns native-rate mono blocks into timestamped 16 kHz [`AudioChunk`]s.
//!
//! Shared by every capture backend: timeline alignment (gap/idle fill, drift
//! correction), resampling, chunk timestamps and statistics.

use ta_core::Result;
use ta_core::audio::{AudioChunk, ChunkSink, ENGINE_SAMPLE_RATE, Track};

use crate::diagnostics::{CaptureEventKind, Diagnostics};
use crate::resample::StreamResampler;
use crate::timeline::{TimelineConfig, TrackTimeline};

/// Silence shorter than this is not reported as an event (it happens at
/// every pause of the loopback stream).
const REPORT_FILL_ABOVE: f64 = 0.5;
/// Dropped audio shorter than this is not reported as an event.
const REPORT_SKIP_ABOVE: f64 = 0.05;

pub struct TrackProcessor {
    track: Track,
    timeline: TrackTimeline,
    resampler: StreamResampler,
    sink: ChunkSink,
    diagnostics: Diagnostics,
    /// 16 kHz samples delivered so far: defines the `t0` of the next chunk.
    samples_out: u64,
    input: Vec<f32>,
    output: Vec<f32>,
    /// Silence accumulated since the last report.
    unreported_fill: f64,
    /// Dropped audio accumulated since the last report.
    unreported_skip: f64,
    /// Time of the last fill or skip, in source seconds.
    last_correction: f64,
}

impl TrackProcessor {
    pub fn new(
        track: Track,
        native_rate: u32,
        sink: ChunkSink,
        diagnostics: Diagnostics,
    ) -> Result<Self> {
        Self::with_config(
            track,
            native_rate,
            sink,
            diagnostics,
            TimelineConfig::default(),
        )
    }

    pub fn with_config(
        track: Track,
        native_rate: u32,
        sink: ChunkSink,
        diagnostics: Diagnostics,
        config: TimelineConfig,
    ) -> Result<Self> {
        diagnostics.update_stats(|s| s.native_rate = native_rate);
        Ok(Self {
            track,
            timeline: TrackTimeline::new(config),
            resampler: StreamResampler::new(native_rate, ENGINE_SAMPLE_RATE)?,
            sink,
            diagnostics,
            samples_out: 0,
            input: Vec::new(),
            output: Vec::new(),
            unreported_fill: 0.0,
            unreported_skip: 0.0,
            last_correction: 0.0,
        })
    }

    pub fn native_rate(&self) -> u32 {
        self.resampler.input_rate()
    }

    /// Handles a block of mono native-rate samples whose last sample arrived
    /// `now` seconds after the source started.
    pub fn push(&mut self, now: f64, samples: &[f32]) -> Result<()> {
        if samples.is_empty() {
            return Ok(());
        }
        let rate = self.native_rate();
        let decision = self.timeline.on_block(now, samples.len(), rate);
        self.input.clear();
        self.input.resize(decision.fill_frames, 0.0);
        self.input
            .extend_from_slice(&samples[decision.skip_frames.min(samples.len())..]);

        let fill_s = decision.fill_frames as f64 / f64::from(rate);
        let skip_s = decision.skip_frames as f64 / f64::from(rate);
        // Corrections are reported as one event once the stream has been on
        // time for a second (a flood or a pause triggers many in a row).
        self.unreported_fill += fill_s;
        self.unreported_skip += skip_s;
        if decision.fill_frames > 0 || decision.skip_frames > 0 {
            self.last_correction = now;
        } else if now - self.last_correction > 1.0 {
            self.report_corrections();
        }
        if let Some(adjust) = decision.rate_adjust {
            self.resampler.set_rate_adjust(adjust)?;
        }
        let rate_adjust_ppm = (self.resampler.rate_adjust() - 1.0) * 1e6;
        let frames = samples.len() as u64;
        self.diagnostics.update_stats(|s| {
            s.frames_in += frames;
            s.filled_seconds += fill_s;
            s.skipped_seconds += skip_s;
            s.rate_adjust_ppm = rate_adjust_ppm;
        });
        self.process_input()
    }

    /// Called when no data arrived for a while; emits silence if needed.
    pub fn idle(&mut self, now: f64) -> Result<()> {
        let rate = self.native_rate();
        let frames = self.timeline.on_idle(now, rate);
        if frames == 0 {
            return Ok(());
        }
        let fill_s = frames as f64 / f64::from(rate);
        self.unreported_fill += fill_s;
        self.last_correction = now;
        self.diagnostics
            .update_stats(|s| s.filled_seconds += fill_s);
        self.input.clear();
        self.input.resize(frames, 0.0);
        self.process_input()
    }

    /// Switches to a new device rate (device reopened). Flushes the old
    /// resampler and marks a timeline boundary.
    pub fn reopen(&mut self, native_rate: u32) -> Result<()> {
        self.flush_resampler()?;
        if native_rate != self.native_rate() {
            self.resampler = StreamResampler::new(native_rate, ENGINE_SAMPLE_RATE)?;
            self.resampler
                .set_rate_adjust(self.timeline.rate_adjust())?;
        }
        self.timeline.mark_boundary();
        self.diagnostics.update_stats(|s| {
            s.native_rate = native_rate;
            s.reopen_count += 1;
        });
        Ok(())
    }

    /// Flushes buffered audio to the sink. Call once when the source stops.
    pub fn finish(&mut self) -> Result<()> {
        self.flush_resampler()?;
        self.report_corrections();
        Ok(())
    }

    fn report_corrections(&mut self) {
        if self.unreported_fill >= REPORT_FILL_ABOVE {
            self.diagnostics.push(
                self.track,
                CaptureEventKind::GapFilled {
                    seconds: self.unreported_fill,
                },
            );
        }
        if self.unreported_skip >= REPORT_SKIP_ABOVE {
            self.diagnostics.push(
                self.track,
                CaptureEventKind::Skipped {
                    seconds: self.unreported_skip,
                },
            );
        }
        self.unreported_fill = 0.0;
        self.unreported_skip = 0.0;
    }

    fn process_input(&mut self) -> Result<()> {
        self.output.clear();
        self.resampler.process(&self.input, &mut self.output)?;
        self.emit();
        Ok(())
    }

    fn flush_resampler(&mut self) -> Result<()> {
        self.output.clear();
        self.resampler.flush(&mut self.output)?;
        self.emit();
        Ok(())
    }

    fn emit(&mut self) {
        if self.output.is_empty() {
            return;
        }
        let t0 = self.samples_out as f64 / f64::from(ENGINE_SAMPLE_RATE);
        let n = self.output.len() as u64;
        self.samples_out += n;
        self.diagnostics.update_stats(|s| s.samples_out += n);
        (self.sink)(AudioChunk {
            track: self.track,
            sample_rate: ENGINE_SAMPLE_RATE,
            t0,
            samples: std::mem::take(&mut self.output),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn collector() -> (ChunkSink, Arc<Mutex<Vec<AudioChunk>>>) {
        let store = Arc::new(Mutex::new(Vec::new()));
        let s = store.clone();
        (Box::new(move |c| s.lock().unwrap().push(c)), store)
    }

    #[test]
    fn chunks_are_contiguous_and_16k() {
        let (sink, store) = collector();
        let mut p = TrackProcessor::new(Track::Mic, 48_000, sink, Diagnostics::new()).unwrap();
        let block = vec![0.1_f32; 480];
        for i in 1..=300 {
            p.push(i as f64 * 0.010, &block).unwrap();
        }
        p.finish().unwrap();
        let chunks = store.lock().unwrap();
        let mut expected_t0 = 0.0;
        let mut total = 0;
        for c in chunks.iter() {
            assert_eq!(c.sample_rate, ENGINE_SAMPLE_RATE);
            assert_eq!(c.track, Track::Mic);
            assert!((c.t0 - expected_t0).abs() < 1e-9);
            expected_t0 += c.duration();
            total += c.samples.len();
        }
        // 3 s of audio, first block placed at 0 (arrived at 10 ms, 10 ms long).
        assert!((total as i64 - 48_000).abs() <= 2, "{total}");
    }

    #[test]
    fn idle_emits_silence_and_reports_long_fills() {
        let (sink, store) = collector();
        let diag = Diagnostics::new();
        let mut p = TrackProcessor::new(Track::System, 48_000, sink, diag.clone()).unwrap();
        // Nothing plays for 2 s.
        for i in 1..=40 {
            p.idle(i as f64 * 0.05).unwrap();
        }
        p.push(2.010, &vec![0.5_f32; 480]).unwrap();
        p.finish().unwrap();
        let total: usize = store.lock().unwrap().iter().map(|c| c.samples.len()).sum();
        assert!((total as i64 - 32_160).abs() <= 2, "{total}");
        assert!(diag.stats().filled_seconds > 1.9);
        assert!(
            diag.events()
                .iter()
                .any(|e| matches!(e.kind, CaptureEventKind::GapFilled { .. }))
        );
    }

    #[test]
    fn device_faster_than_real_time_is_trimmed_and_reported_once() {
        // The ALSA `null` device delivers zeros far faster than real time.
        let (sink, store) = collector();
        let diag = Diagnostics::new();
        let mut p = TrackProcessor::new(Track::Mic, 48_000, sink, diag.clone()).unwrap();
        for i in 1..=1_000 {
            // 1 000 blocks of 10 ms within 100 ms of wall time.
            p.push(i as f64 * 0.000_1, &[0.0; 480]).unwrap();
        }
        p.finish().unwrap();
        let total: usize = store.lock().unwrap().iter().map(|c| c.samples.len()).sum();
        // At most the 0.2 s tolerance ahead of the wall clock.
        assert!(total <= (0.31 * 16_000.0) as usize, "{total}");
        let skips = diag
            .events()
            .iter()
            .filter(|e| matches!(e.kind, CaptureEventKind::Skipped { .. }))
            .count();
        assert_eq!(skips, 1);
        assert!(diag.stats().skipped_seconds > 9.0);
    }

    #[test]
    fn reopen_with_other_rate_keeps_timeline() {
        let (sink, store) = collector();
        let diag = Diagnostics::new();
        let mut p = TrackProcessor::new(Track::Mic, 48_000, sink, diag.clone()).unwrap();
        for i in 1..=100 {
            p.push(i as f64 * 0.010, &[0.0; 480]).unwrap();
        }
        p.reopen(44_100).unwrap();
        // New device starts delivering 300 ms later.
        for i in 1..=100 {
            p.push(1.3 + i as f64 * 0.010, &[0.0; 441]).unwrap();
        }
        p.finish().unwrap();
        let total: usize = store.lock().unwrap().iter().map(|c| c.samples.len()).sum();
        // 2.3 s of timeline in total.
        assert!((total as i64 - 36_800).abs() <= 4, "{total}");
        assert_eq!(diag.stats().native_rate, 44_100);
        assert_eq!(diag.stats().reopen_count, 1);
    }
}
