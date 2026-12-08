//! Streaming conversion of mono audio to the engine rate (16 kHz).
//!
//! Wraps rubato's asynchronous sinc resampler: band-limited (no aliasing when
//! downsampling 48 kHz to 16 kHz) and adjustable, so the capture timeline can
//! be locked to the wall clock by nudging the ratio a few hundred ppm.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Adjustable, Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};
use ta_core::{Error, Result};

/// Input frames processed per resampler call.
const CHUNK_FRAMES: usize = 512;
/// Largest relative ratio change the resampler accepts (±1 %). The drift
/// controller stays well below this.
const MAX_RELATIVE_RATIO: f64 = 1.01;

/// Streaming mono resampler from an arbitrary device rate to `output_rate`.
///
/// Accepts input blocks of any size, keeps the remainder internally, and
/// returns output aligned with the input: the filter start-up delay is
/// trimmed, so output sample `k` corresponds to input time `k / output_rate`.
pub struct StreamResampler {
    inner: Async<f32>,
    input_rate: u32,
    output_rate: u32,
    pending: Vec<f32>,
    scratch_out: Vec<f32>,
    /// Output frames still to drop to compensate the filter delay.
    delay_to_trim: usize,
    rate_adjust: f64,
    /// Expected output frames for all input so far (fractional), used to cut
    /// the tail exactly when flushing.
    expected_out: f64,
    emitted_out: u64,
}

fn resample_error(e: impl std::fmt::Display) -> Error {
    Error::Audio(format!("resampler: {e}"))
}

impl StreamResampler {
    pub fn new(input_rate: u32, output_rate: u32) -> Result<Self> {
        if input_rate == 0 || output_rate == 0 {
            return Err(Error::Audio(format!(
                "invalid sample rates {input_rate} -> {output_rate}"
            )));
        }
        let ratio = f64::from(output_rate) / f64::from(input_rate);
        let params = SincInterpolationParameters::new(128, WindowFunction::BlackmanHarris2)
            .interpolation(SincInterpolationType::Quadratic);
        let inner = Async::<f32>::new_sinc(
            ratio,
            MAX_RELATIVE_RATIO,
            &params,
            CHUNK_FRAMES,
            1,
            FixedAsync::Input,
        )
        .map_err(resample_error)?;
        let delay_to_trim = inner.output_delay();
        let scratch_out = vec![0.0; inner.output_frames_max()];
        Ok(Self {
            inner,
            input_rate,
            output_rate,
            pending: Vec::with_capacity(CHUNK_FRAMES * 4),
            scratch_out,
            delay_to_trim,
            rate_adjust: 1.0,
            expected_out: 0.0,
            emitted_out: 0,
        })
    }

    pub fn input_rate(&self) -> u32 {
        self.input_rate
    }

    pub fn output_rate(&self) -> u32 {
        self.output_rate
    }

    /// Current relative ratio correction (1.0 = nominal).
    pub fn rate_adjust(&self) -> f64 {
        self.rate_adjust
    }

    /// Sets the relative ratio correction (`> 1` produces more output per
    /// input). Clamped to ±0.5 %. The change is ramped over one chunk.
    pub fn set_rate_adjust(&mut self, rel: f64) -> Result<()> {
        let rel = rel.clamp(1.0 / 1.005, 1.005);
        self.inner
            .set_resample_ratio_relative(rel, true)
            .map_err(resample_error)?;
        self.rate_adjust = rel;
        Ok(())
    }

    /// Input frames buffered and not yet resampled.
    pub fn pending_input_frames(&self) -> usize {
        self.pending.len()
    }

    /// Resamples `input` and appends the available output to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<()> {
        self.expected_out += input.len() as f64 * self.current_ratio();
        self.pending.extend_from_slice(input);
        self.drain(out)
    }

    /// Pushes the buffered tail through the filter and appends the remaining
    /// output, so the total output length matches the total input duration.
    /// The resampler can be reused afterwards (state is reset).
    pub fn flush(&mut self, out: &mut Vec<f32>) -> Result<()> {
        let target = self.expected_out.round() as u64;
        let start_len = out.len();
        // Feed silence until every real input frame has come out of the filter.
        let mut guard = 0;
        while self.emitted_out < target && guard < 64 {
            self.pending.resize(self.pending.len() + CHUNK_FRAMES, 0.0);
            self.drain(out)?;
            guard += 1;
        }
        // Cut the silence that came out after the real tail.
        if self.emitted_out > target {
            let extra = usize::try_from(self.emitted_out - target).unwrap_or(usize::MAX);
            let len = out.len().saturating_sub(extra).max(start_len);
            out.truncate(len);
        }
        self.inner.reset();
        // `reset` restores the nominal ratio: keep the drift correction.
        self.inner
            .set_resample_ratio_relative(self.rate_adjust, false)
            .map_err(resample_error)?;
        self.pending.clear();
        self.delay_to_trim = self.inner.output_delay();
        self.expected_out = 0.0;
        self.emitted_out = 0;
        Ok(())
    }

    fn current_ratio(&self) -> f64 {
        f64::from(self.output_rate) / f64::from(self.input_rate) * self.rate_adjust
    }

    fn drain(&mut self, out: &mut Vec<f32>) -> Result<()> {
        let mut consumed = 0;
        loop {
            let need = self.inner.input_frames_next();
            if self.pending.len() - consumed < need {
                break;
            }
            let input = InterleavedSlice::new(&self.pending[consumed..consumed + need], 1, need)
                .map_err(resample_error)?;
            let capacity = self.scratch_out.len();
            let mut output = InterleavedSlice::new_mut(&mut self.scratch_out, 1, capacity)
                .map_err(resample_error)?;
            let (read, written) = self
                .inner
                .process_into_buffer(&input, &mut output, None)
                .map_err(resample_error)?;
            consumed += read;
            let trim = self.delay_to_trim.min(written);
            self.delay_to_trim -= trim;
            out.extend_from_slice(&self.scratch_out[trim..written]);
            self.emitted_out += (written - trim) as u64;
        }
        self.pending.drain(..consumed);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    fn sine(freq: f32, rate: u32, seconds: f32) -> Vec<f32> {
        let n = (rate as f32 * seconds) as usize;
        (0..n)
            .map(|i| 0.5 * (2.0 * PI * freq * i as f32 / rate as f32).sin())
            .collect()
    }

    fn resample_all(input: &[f32], from: u32, to: u32, block: usize) -> Vec<f32> {
        let mut r = StreamResampler::new(from, to).unwrap();
        let mut out = Vec::new();
        for chunk in input.chunks(block) {
            r.process(chunk, &mut out).unwrap();
        }
        r.flush(&mut out).unwrap();
        out
    }

    /// Amplitude of `freq` in `x` (single-bin DFT, normalised so a sine of
    /// amplitude A gives A).
    fn tone_amplitude(x: &[f32], freq: f32, rate: u32) -> f32 {
        let (mut re, mut im) = (0.0_f64, 0.0_f64);
        for (i, &s) in x.iter().enumerate() {
            let ph = 2.0 * std::f64::consts::PI * f64::from(freq) * i as f64 / f64::from(rate);
            re += f64::from(s) * ph.cos();
            im += f64::from(s) * ph.sin();
        }
        (2.0 * (re * re + im * im).sqrt() / x.len() as f64) as f32
    }

    /// Phase (radians) of `freq` in `x`.
    fn phase(x: &[f32], freq: f32, rate: u32) -> f64 {
        let (mut re, mut im) = (0.0_f64, 0.0_f64);
        for (i, &s) in x.iter().enumerate() {
            let ph = 2.0 * std::f64::consts::PI * f64::from(freq) * i as f64 / f64::from(rate);
            re += f64::from(s) * ph.cos();
            im += f64::from(s) * ph.sin();
        }
        im.atan2(re)
    }

    #[test]
    fn duration_is_preserved_for_common_rates() {
        for &(from, block) in &[(48_000, 480), (44_100, 441), (32_000, 333), (16_000, 160)] {
            let input = sine(440.0, from, 3.0);
            let out = resample_all(&input, from, 16_000, block);
            let expected = input.len() as f64 * 16_000.0 / f64::from(from);
            assert!(
                (out.len() as f64 - expected).abs() <= 1.0,
                "{from} Hz: got {} samples, expected {expected}",
                out.len()
            );
        }
    }

    #[test]
    fn in_band_tone_is_preserved_and_aligned() {
        let input = sine(1_000.0, 48_000, 2.0);
        let out = resample_all(&input, 48_000, 16_000, 480);
        // Skip edges (filter transients).
        let mid = &out[1_600..out.len() - 1_600];
        let amp = tone_amplitude(mid, 1_000.0, 16_000);
        assert!((amp - 0.5).abs() < 0.02, "amplitude {amp}");

        // Alignment: the filter delay is trimmed, so the output phase matches
        // the ideal 16 kHz sine within one output sample (62.5 us).
        let ideal = sine(1_000.0, 16_000, 2.0);
        let delay =
            phase(mid, 1_000.0, 16_000) - phase(&ideal[1_600..1_600 + mid.len()], 1_000.0, 16_000);
        let delay_s = delay / (2.0 * std::f64::consts::PI * 1_000.0);
        assert!(delay_s.abs() < 1.0 / 16_000.0, "delay {delay_s} s");
    }

    #[test]
    fn out_of_band_tone_does_not_alias() {
        // 10 kHz is above the 8 kHz Nyquist of 16 kHz: a naive decimator would
        // fold it to 6 kHz.
        let input = sine(10_000.0, 48_000, 2.0);
        let out = resample_all(&input, 48_000, 16_000, 480);
        let mid = &out[1_600..out.len() - 1_600];
        let alias = tone_amplitude(mid, 6_000.0, 16_000);
        assert!(alias < 0.005, "alias amplitude {alias} (input 0.5)");
        assert!(crate::convert::rms(mid) < 0.01);
    }

    #[test]
    fn rate_adjust_changes_output_length() {
        let input = sine(440.0, 48_000, 10.0);
        let mut r = StreamResampler::new(48_000, 16_000).unwrap();
        r.set_rate_adjust(1.001).unwrap(); // +1000 ppm
        let mut out = Vec::new();
        for chunk in input.chunks(480) {
            r.process(chunk, &mut out).unwrap();
        }
        r.flush(&mut out).unwrap();
        let expected = 160_000.0 * 1.001;
        assert!((out.len() as f64 - expected).abs() < 3.0, "{}", out.len());
    }

    #[test]
    fn flush_keeps_rate_adjust() {
        let mut r = StreamResampler::new(16_000, 16_000).unwrap();
        r.set_rate_adjust(1.002).unwrap();
        let mut out = Vec::new();
        r.process(&[0.1; 1_000], &mut out).unwrap();
        r.flush(&mut out).unwrap();
        out.clear();
        r.process(&vec![0.1; 160_000], &mut out).unwrap();
        r.flush(&mut out).unwrap();
        assert!((out.len() as f64 - 160_320.0).abs() < 3.0, "{}", out.len());
    }

    #[test]
    fn rate_adjust_is_clamped() {
        let mut r = StreamResampler::new(48_000, 16_000).unwrap();
        r.set_rate_adjust(1.5).unwrap();
        assert!((r.rate_adjust() - 1.005).abs() < 1e-12);
    }

    #[test]
    fn invalid_rate_is_rejected() {
        assert!(StreamResampler::new(0, 16_000).is_err());
    }
}
