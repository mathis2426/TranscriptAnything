//! Offline checks of a two-track recording.
//!
//! When the meeting is played on loudspeakers, the microphone also picks up
//! the system audio. Cross-correlating the energy envelopes of both tracks
//! then gives the real acoustic offset between them; comparing it at the
//! start and at the end of a recording measures the drift independently of
//! the capture clocks.

/// Envelope resolution: 1 ms.
const ENVELOPE_RATE: u32 = 1_000;

/// Result of [`estimate_offset`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OffsetEstimate {
    /// Delay of `other` relative to `reference`, in seconds (positive:
    /// `other` lags behind).
    pub lag_s: f64,
    /// Normalised correlation at that lag, in `[-1, 1]`. Below ~0.3 the
    /// estimate is not reliable (headphones, no common sound).
    pub correlation: f64,
}

/// Rectified, mean-removed envelope at [`ENVELOPE_RATE`].
fn envelope(x: &[f32], sample_rate: u32) -> Vec<f64> {
    let block = (sample_rate / ENVELOPE_RATE).max(1) as usize;
    let mut env: Vec<f64> = x
        .chunks_exact(block)
        .map(|b| b.iter().map(|s| f64::from(s.abs())).sum::<f64>() / block as f64)
        .collect();
    let mean = env.iter().sum::<f64>() / env.len().max(1) as f64;
    env.iter_mut().for_each(|v| *v -= mean);
    env
}

/// Estimates the delay of `other` relative to `reference` (same sample rate),
/// searching lags up to `max_lag_s`. Returns `None` when a signal is silent
/// or too short.
pub fn estimate_offset(
    reference: &[f32],
    other: &[f32],
    sample_rate: u32,
    max_lag_s: f64,
) -> Option<OffsetEstimate> {
    let a = envelope(reference, sample_rate);
    let b = envelope(other, sample_rate);
    let n = a.len().min(b.len());
    let max_lag = (max_lag_s * f64::from(ENVELOPE_RATE)) as isize;
    if n < 4 * max_lag.unsigned_abs() || n == 0 {
        return None;
    }
    let energy_a: f64 = a[..n].iter().map(|v| v * v).sum();
    let energy_b: f64 = b[..n].iter().map(|v| v * v).sum();
    if energy_a <= 1e-12 || energy_b <= 1e-12 {
        return None;
    }
    let norm = (energy_a * energy_b).sqrt();
    let mut best = (0_isize, f64::NEG_INFINITY);
    for lag in -max_lag..=max_lag {
        // other[i + lag] ≈ reference[i]
        let mut sum = 0.0;
        for i in 0..n as isize {
            let j = i + lag;
            if j >= 0 && (j as usize) < n {
                sum += a[i as usize] * b[j as usize];
            }
        }
        if sum > best.1 {
            best = (lag, sum);
        }
    }
    Some(OffsetEstimate {
        lag_s: best.0 as f64 / f64::from(ENVELOPE_RATE),
        correlation: best.1 / norm,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic bursts of noise (speech-like on/off pattern).
    fn bursts(n: usize, seed: u32) -> Vec<f32> {
        let mut state = seed;
        (0..n)
            .map(|i| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (state >> 8) as f32 / (1 << 24) as f32 - 0.5;
                // On/off pattern in 150 ms blocks, different for each seed.
                let block = (i / 2_400) as u32 ^ seed.wrapping_mul(0x9E37_79B9);
                let on = !(block.wrapping_mul(0x85EB_CA6B) >> 16).is_multiple_of(3);
                if on { noise } else { noise * 0.01 }
            })
            .collect()
    }

    #[test]
    fn finds_known_delay() {
        let rate = 16_000;
        let a = bursts(rate * 20, 7);
        let delay = (0.037 * rate as f64) as usize; // 37 ms
        let mut b = vec![0.0; delay];
        b.extend(a.iter().map(|s| s * 0.3)); // quieter, as through the air
        b.truncate(a.len());
        let est = estimate_offset(&a, &b, rate as u32, 0.5).unwrap();
        assert!((est.lag_s - 0.037).abs() <= 0.0015, "{est:?}");
        assert!(est.correlation > 0.8, "{est:?}");

        let est = estimate_offset(&b, &a, rate as u32, 0.5).unwrap();
        assert!((est.lag_s + 0.037).abs() <= 0.0015, "{est:?}");
    }

    #[test]
    fn unrelated_signals_correlate_poorly() {
        let a = bursts(16_000 * 10, 1);
        let b = bursts(16_000 * 10, 99);
        let est = estimate_offset(&a, &b, 16_000, 0.5).unwrap();
        assert!(est.correlation < 0.5, "{est:?}");
    }

    #[test]
    fn silence_or_short_input_gives_none() {
        assert!(estimate_offset(&[0.0; 32_000], &[0.0; 32_000], 16_000, 0.5).is_none());
        assert!(estimate_offset(&[0.1; 100], &[0.1; 100], 16_000, 0.5).is_none());
    }
}
