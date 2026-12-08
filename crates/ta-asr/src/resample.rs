//! Streaming rational resampler (windowed sinc, polyphase table).
//!
//! Pure Rust, no dependency. Used to feed Kyutai (24 kHz) from the 16 kHz
//! engine stream and by `asr_lab` to convert WAV files to 16 kHz.
//!
//! Output sample `n` is the band-limited interpolation of the input at time
//! `n / output_rate`: there is no group delay, the resampler buffers
//! `half_taps` input samples of look-ahead instead.

/// Zero crossings of the sinc kernel on each side, at the narrower of the two
/// rates. 16 gives > 60 dB stop-band attenuation with a Blackman window.
const ZERO_CROSSINGS: usize = 16;
/// Cut-off as a fraction of the narrower Nyquist frequency.
const ROLLOFF: f64 = 0.94;

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        let px = std::f64::consts::PI * x;
        px.sin() / px
    }
}

/// Blackman window over `[-1, 1]`.
fn blackman(x: f64) -> f64 {
    if x.abs() >= 1.0 {
        return 0.0;
    }
    let a = std::f64::consts::PI * (x + 1.0);
    0.42 - 0.5 * a.cos() + 0.08 * (2.0 * a).cos()
}

/// Streaming mono resampler between two integer sample rates.
#[derive(Debug, Clone)]
pub struct Resampler {
    from: u32,
    to: u32,
    /// Reduced ratio: output `n` sits at input position `n * down / up`.
    up: u64,
    down: u64,
    /// Taps on each side of the interpolation point, in input samples.
    half: usize,
    /// `up` phases x `2 * half` taps.
    table: Vec<f32>,
    /// Input samples not yet fully consumed; `buf[0]` has absolute index `base`.
    buf: Vec<f32>,
    base: u64,
    /// Total input samples received.
    received: u64,
    /// Next output index to produce.
    next_out: u64,
}

impl Resampler {
    /// Creates a resampler from `from` Hz to `to` Hz (both non-zero).
    pub fn new(from: u32, to: u32) -> Self {
        assert!(from > 0 && to > 0, "sample rates must be non-zero");
        let g = gcd(u64::from(from), u64::from(to));
        let up = u64::from(to) / g;
        let down = u64::from(from) / g;
        // Downsampling: widen the kernel so it low-passes at the output Nyquist.
        let scale = (f64::from(to) / f64::from(from)).min(1.0) * ROLLOFF;
        let half = (ZERO_CROSSINGS as f64 / scale).ceil() as usize;
        let mut table = Vec::with_capacity(up as usize * 2 * half);
        for phase in 0..up {
            let frac = phase as f64 / up as f64;
            for j in 0..2 * half {
                // Tap j multiplies input sample i0 - half + 1 + j.
                let dist = frac + half as f64 - 1.0 - j as f64;
                let w = scale * sinc(scale * dist) * blackman(dist / half as f64);
                table.push(w as f32);
            }
        }
        Self {
            from,
            to,
            up,
            down,
            half,
            table,
            buf: Vec::new(),
            base: 0,
            received: 0,
            next_out: 0,
        }
    }

    pub fn input_rate(&self) -> u32 {
        self.from
    }

    pub fn output_rate(&self) -> u32 {
        self.to
    }

    /// Input samples of look-ahead the resampler needs (its latency).
    pub fn lookahead(&self) -> usize {
        self.half
    }

    /// Appends the output available after pushing `input`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.up == self.down {
            out.extend_from_slice(input);
            self.received += input.len() as u64;
            self.next_out = self.received;
            return;
        }
        self.buf.extend_from_slice(input);
        self.received += input.len() as u64;
        self.drain(self.received, out);
    }

    /// Emits the tail (padding with silence) so the total output length is
    /// `round(input_len * to / from)`, then resets the internal state.
    pub fn flush(&mut self, out: &mut Vec<f32>) {
        if self.up != self.down {
            let pad = self.half + 1;
            self.buf.extend(std::iter::repeat_n(0.0, pad));
            let target = (self.received * self.up + self.down / 2) / self.down;
            self.drain_until(self.received + pad as u64, target, out);
        }
        self.reset();
    }

    /// Forgets all buffered input.
    pub fn reset(&mut self) {
        self.buf.clear();
        self.base = 0;
        self.received = 0;
        self.next_out = 0;
    }

    fn drain(&mut self, available: u64, out: &mut Vec<f32>) {
        self.drain_until(available, u64::MAX, out);
    }

    fn drain_until(&mut self, available: u64, max_out: u64, out: &mut Vec<f32>) {
        let taps = 2 * self.half;
        while self.next_out < max_out {
            let m = self.next_out * self.down;
            let i0 = m / self.up;
            let phase = (m % self.up) as usize;
            // Needs input up to index i0 + half (inclusive).
            if i0 + self.half as u64 >= available {
                break;
            }
            let first = i0 as i64 - self.half as i64 + 1;
            let coeffs = &self.table[phase * taps..(phase + 1) * taps];
            let mut acc = 0.0f32;
            for (j, c) in coeffs.iter().enumerate() {
                let idx = first + j as i64;
                if idx < self.base as i64 {
                    continue; // before the start of the stream: silence
                }
                acc += c * self.buf[(idx - self.base as i64) as usize];
            }
            out.push(acc);
            self.next_out += 1;
        }
        // Drop input that no future output needs.
        let next_i0 = self.next_out * self.down / self.up;
        let keep_from = (next_i0 + 1).saturating_sub(self.half as u64);
        if keep_from > self.base {
            let drop = ((keep_from - self.base) as usize).min(self.buf.len());
            self.buf.drain(..drop);
            self.base += drop as u64;
        }
    }
}

/// Resamples a whole buffer at once.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to {
        return input.to_vec();
    }
    let mut r = Resampler::new(from, to);
    let mut out = Vec::with_capacity(input.len() * to as usize / from as usize + 1);
    r.process(input, &mut out);
    r.flush(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f64, rate: u32, secs: f64) -> Vec<f32> {
        let n = (f64::from(rate) * secs) as usize;
        (0..n)
            .map(|i| (2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(rate)).sin() as f32)
            .collect()
    }

    /// Amplitude of `freq` in `x` (single-bin DFT), normalised to 1 for a unit sine.
    fn amplitude(x: &[f32], freq: f64, rate: u32) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &v) in x.iter().enumerate() {
            let a = 2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(rate);
            re += f64::from(v) * a.cos();
            im += f64::from(v) * a.sin();
        }
        2.0 * (re * re + im * im).sqrt() / x.len() as f64
    }

    #[test]
    fn output_length_matches_duration() {
        for (from, to) in [(16_000, 24_000), (44_100, 16_000), (48_000, 16_000)] {
            let x = vec![0.1; from as usize];
            let y = resample(&x, from, to);
            assert_eq!(y.len(), to as usize, "{from} -> {to}");
        }
    }

    #[test]
    fn keeps_in_band_tone_and_phase() {
        let x = tone(440.0, 16_000, 1.0);
        let y = resample(&x, 16_000, 24_000);
        let expected = tone(440.0, 24_000, 1.0);
        // Skip the edges (zero padding before the start / after the end).
        let mid = 1_000..23_000;
        let err = y[mid.clone()]
            .iter()
            .zip(&expected[mid])
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(err < 0.01, "max error {err}");
    }

    #[test]
    fn removes_aliasing_when_downsampling() {
        // 12 kHz cannot exist at 16 kHz: it must be filtered, not folded to 4 kHz.
        let x = tone(12_000.0, 48_000, 0.5);
        let y = resample(&x, 48_000, 16_000);
        assert!(amplitude(&y, 4_000.0, 16_000) < 0.01);
        let x = tone(1_000.0, 48_000, 0.5);
        let y = resample(&x, 48_000, 16_000);
        assert!((amplitude(&y, 1_000.0, 16_000) - 1.0).abs() < 0.02);
    }

    #[test]
    fn streaming_equals_one_shot() {
        let x = tone(300.0, 16_000, 0.7);
        let one_shot = resample(&x, 16_000, 24_000);
        let mut r = Resampler::new(16_000, 24_000);
        let mut out = Vec::new();
        let mut i = 0;
        let mut step = 1;
        while i < x.len() {
            let end = (i + step).min(x.len());
            r.process(&x[i..end], &mut out);
            i = end;
            step = step % 700 + 37;
        }
        r.flush(&mut out);
        assert_eq!(out.len(), one_shot.len());
        let err = out
            .iter()
            .zip(&one_shot)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(err < 1e-5, "max error {err}");
    }

    #[test]
    fn identity_rate_is_a_copy() {
        let x = vec![0.5, -0.5, 0.25];
        assert_eq!(resample(&x, 16_000, 16_000), x);
    }
}
