//! Sample format conversion, mono downmix and level metering.

use cpal::{FromSample, Sample};

/// Downmixes interleaved frames of any cpal sample type to mono `f32` by
/// averaging the channels, appending the result to `out`.
///
/// A trailing partial frame is ignored. `channels == 0` appends nothing.
pub fn downmix_into<T>(interleaved: &[T], channels: usize, out: &mut Vec<f32>)
where
    T: Sample,
    f32: FromSample<T>,
{
    if channels == 0 {
        return;
    }
    out.reserve(interleaved.len() / channels);
    if channels == 1 {
        out.extend(interleaved.iter().map(|&s| f32::from_sample(s)));
        return;
    }
    let scale = 1.0 / channels as f32;
    out.extend(
        interleaved
            .chunks_exact(channels)
            .map(|frame| frame.iter().map(|&s| f32::from_sample(s)).sum::<f32>() * scale),
    );
}

/// Decodes little-endian `f32` bytes (the WASAPI float mix format) and
/// downmixes them to mono, appending to `out`.
pub fn downmix_f32_le_bytes_into(bytes: &[u8], channels: usize, out: &mut Vec<f32>) {
    if channels == 0 {
        return;
    }
    let frame_bytes = 4 * channels;
    let scale = 1.0 / channels as f32;
    out.reserve(bytes.len() / frame_bytes);
    out.extend(bytes.chunks_exact(frame_bytes).map(|frame| {
        frame
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .sum::<f32>()
            * scale
    }));
}

/// Root mean square of a block of samples (0 for an empty block).
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

/// Converts a linear level to dBFS, floored at -120 dB.
pub fn to_dbfs(level: f32) -> f32 {
    if level <= 1e-6 {
        -120.0
    } else {
        20.0 * level.log10()
    }
}

/// Converts a `[-1, 1]` float sample to 16-bit PCM, clamping out-of-range
/// values.
pub fn f32_to_i16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_f32_is_averaged() {
        let mut out = Vec::new();
        downmix_into(&[1.0_f32, 0.0, 0.5, 0.5, -1.0, 1.0], 2, &mut out);
        assert_eq!(out, vec![0.5, 0.5, 0.0]);
    }

    #[test]
    fn mono_passes_through() {
        let mut out = Vec::new();
        downmix_into(&[0.1_f32, -0.2], 1, &mut out);
        assert_eq!(out, vec![0.1, -0.2]);
    }

    #[test]
    fn integer_formats_are_scaled() {
        let mut out = Vec::new();
        downmix_into(&[i16::MAX, i16::MAX, i16::MIN, i16::MIN], 2, &mut out);
        assert!((out[0] - 1.0).abs() < 1e-3);
        assert!((out[1] + 1.0).abs() < 1e-3);

        out.clear();
        // u16 midpoint is silence.
        downmix_into(&[32768_u16], 1, &mut out);
        assert!(out[0].abs() < 1e-3);
    }

    #[test]
    fn partial_frame_and_zero_channels_are_ignored() {
        let mut out = Vec::new();
        downmix_into(&[0.2_f32, 0.4, 0.9], 2, &mut out);
        assert_eq!(out.len(), 1);
        downmix_into(&[0.2_f32], 0, &mut out);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn six_channels_average() {
        let mut out = Vec::new();
        downmix_into(&[0.6_f32, 0.6, 0.0, 0.0, 0.0, 0.0], 6, &mut out);
        assert!((out[0] - 0.2).abs() < 1e-6);
    }

    #[test]
    fn le_bytes_are_decoded_and_downmixed() {
        let mut bytes = Vec::new();
        for s in [0.25_f32, 0.75, -0.5, -0.5] {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        let mut out = Vec::new();
        downmix_f32_le_bytes_into(&bytes, 2, &mut out);
        assert_eq!(out, vec![0.5, -0.5]);
    }

    #[test]
    fn rms_of_full_scale_sine_is_one_over_sqrt2() {
        let sine: Vec<f32> = (0..16_000)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 16_000.0).sin())
            .collect();
        assert!((rms(&sine) - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3);
        assert!((to_dbfs(rms(&sine)) + 3.01).abs() < 0.05);
        assert_eq!(rms(&[]), 0.0);
        assert_eq!(to_dbfs(0.0), -120.0);
    }

    #[test]
    fn i16_conversion_clamps() {
        assert_eq!(f32_to_i16(2.0), i16::MAX);
        assert_eq!(f32_to_i16(-2.0), -i16::MAX);
        assert_eq!(f32_to_i16(0.0), 0);
    }
}
