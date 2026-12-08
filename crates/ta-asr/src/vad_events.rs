//! Turns the output of a segment-based VAD (sherpa-onnx Silero: a "speech
//! detected" flag plus completed segments) into [`VadEvent`]s.
//!
//! `SpeechStart` is emitted as soon as speech is detected, with an estimated
//! time (now − detection delay), so the live pipeline can start without
//! waiting for the end of the utterance. When a segment completes without an
//! early start (detection flag missed between two pushes), its exact start is
//! used. `SpeechEnd` always uses the exact end of the segment.

use ta_core::vad::VadEvent;

/// A completed speech segment, in samples from the start of the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleSegment {
    pub start: u64,
    pub len: u64,
}

/// State machine from VAD observations to events.
#[derive(Debug, Clone)]
pub struct VadEventTracker {
    sample_rate: f64,
    /// Detection delay subtracted from "now" for early starts, in seconds.
    detection_delay: f64,
    start_emitted: bool,
}

impl VadEventTracker {
    pub fn new(sample_rate: u32, detection_delay: f64) -> Self {
        Self {
            sample_rate: f64::from(sample_rate),
            detection_delay,
            start_emitted: false,
        }
    }

    /// Feeds the observations made after a push: segments completed during the
    /// push (in order), whether speech is currently detected, and the number
    /// of samples seen so far.
    pub fn observe(
        &mut self,
        completed: &[SampleSegment],
        detected: bool,
        samples_seen: u64,
    ) -> Vec<VadEvent> {
        let mut events = Vec::new();
        for seg in completed {
            if !self.start_emitted {
                events.push(VadEvent::SpeechStart {
                    t: seg.start as f64 / self.sample_rate,
                });
            }
            events.push(VadEvent::SpeechEnd {
                t: (seg.start + seg.len) as f64 / self.sample_rate,
            });
            self.start_emitted = false;
        }
        if detected && !self.start_emitted {
            let now = samples_seen as f64 / self.sample_rate;
            events.push(VadEvent::SpeechStart {
                t: (now - self.detection_delay).max(0.0),
            });
            self.start_emitted = true;
        }
        events
    }

    /// End of stream: segments flushed by the VAD, then closes an utterance
    /// still open (no segment came out) at `samples_seen`.
    pub fn finish(&mut self, flushed: &[SampleSegment], samples_seen: u64) -> Vec<VadEvent> {
        let mut events = self.observe(flushed, false, samples_seen);
        if self.start_emitted {
            events.push(VadEvent::SpeechEnd {
                t: samples_seen as f64 / self.sample_rate,
            });
            self.start_emitted = false;
        }
        events
    }

    pub fn reset(&mut self) {
        self.start_emitted = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 16_000;

    #[test]
    fn early_start_then_exact_end() {
        let mut t = VadEventTracker::new(SR, 0.3);
        assert!(t.observe(&[], false, 16_000).is_empty());
        let e = t.observe(&[], true, 24_000);
        assert_eq!(e, [VadEvent::SpeechStart { t: 1.2 }]);
        assert!(
            t.observe(&[], true, 32_000).is_empty(),
            "start emitted once"
        );
        let seg = SampleSegment {
            start: 18_000,
            len: 20_000,
        };
        let e = t.observe(&[seg], false, 48_000);
        assert_eq!(e, [VadEvent::SpeechEnd { t: 2.375 }]);
    }

    #[test]
    fn missed_detection_uses_segment_start() {
        let mut t = VadEventTracker::new(SR, 0.3);
        let segs = [
            SampleSegment {
                start: 0,
                len: 8_000,
            },
            SampleSegment {
                start: 16_000,
                len: 8_000,
            },
        ];
        let e = t.observe(&segs, true, 40_000);
        assert_eq!(
            e,
            [
                VadEvent::SpeechStart { t: 0.0 },
                VadEvent::SpeechEnd { t: 0.5 },
                VadEvent::SpeechStart { t: 1.0 },
                VadEvent::SpeechEnd { t: 1.5 },
                VadEvent::SpeechStart { t: 2.2 },
            ]
        );
    }

    #[test]
    fn finish_closes_open_utterance() {
        let mut t = VadEventTracker::new(SR, 0.3);
        t.observe(&[], true, 8_000);
        assert_eq!(t.finish(&[], 32_000), [VadEvent::SpeechEnd { t: 2.0 }]);
        assert!(t.finish(&[], 40_000).is_empty());
        t.observe(&[], true, 8_000);
        let seg = SampleSegment {
            start: 0,
            len: 9_600,
        };
        assert_eq!(t.finish(&[seg], 16_000), [VadEvent::SpeechEnd { t: 0.6 }]);
    }
}
