//! Side channel for capture events and statistics.
//!
//! The `ta_core::audio::AudioSource` contract only carries audio. Device
//! changes, stream errors and clock corrections are reported here so that the
//! recorder can write them into the manifest and the UI can show them.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use ta_core::audio::Track;

/// What happened on a capture source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CaptureEventKind {
    /// The stream is open on `device`.
    Started { device: String },
    /// The device was lost (unplugged, disabled, stream invalidated).
    DeviceLost { reason: String },
    /// The system default device changed while following the default.
    DefaultDeviceChanged { from: String, to: String },
    /// The stream was reopened after a loss or a change.
    Reopened { device: String },
    /// Silence was inserted to keep the track aligned with the wall clock.
    GapFilled { seconds: f64 },
    /// Audio was dropped because the track ran ahead of the wall clock.
    Skipped { seconds: f64 },
    /// The driver reported a discontinuity (overrun, glitch).
    Discontinuity,
    /// Non-fatal error reported by the backend.
    Error { message: String },
}

/// A timestamped capture event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureEvent {
    /// Wall-clock time of the event, in milliseconds since the Unix epoch.
    pub at_unix_ms: u64,
    pub track: Track,
    #[serde(flatten)]
    pub kind: CaptureEventKind,
}

/// Running statistics of one capture track.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TrackStats {
    /// Native sample rate of the device currently open (0 before opening).
    pub native_rate: u32,
    /// Native channel count of the device currently open.
    pub native_channels: u16,
    /// Clock correction currently applied by the resampler, in parts per
    /// million (positive: the device runs slow compared to the wall clock).
    pub rate_adjust_ppm: f64,
    /// Total silence inserted to fill gaps (device silent, stalls, reopen).
    pub filled_seconds: f64,
    /// Total audio dropped because the track was ahead of the wall clock.
    pub skipped_seconds: f64,
    /// Native frames received from the device.
    pub frames_in: u64,
    /// 16 kHz samples delivered to the sink.
    pub samples_out: u64,
    /// Number of times the device was (re)opened after the first open.
    pub reopen_count: u32,
}

#[derive(Debug, Default)]
struct Inner {
    events: Vec<CaptureEvent>,
    stats: TrackStats,
}

/// Shared, cloneable handle to the events and statistics of a source.
#[derive(Debug, Clone, Default)]
pub struct Diagnostics {
    inner: Arc<Mutex<Inner>>,
}

/// Upper bound on stored events, so a flapping device cannot grow memory
/// without limit during a long recording.
const MAX_EVENTS: usize = 10_000;

impl Diagnostics {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while holding the lock leaves plain data behind: keep going.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn push(&self, track: Track, kind: CaptureEventKind) {
        let mut inner = self.lock();
        if inner.events.len() < MAX_EVENTS {
            inner.events.push(CaptureEvent {
                at_unix_ms: unix_ms_now(),
                track,
                kind,
            });
        }
    }

    pub fn events(&self) -> Vec<CaptureEvent> {
        self.lock().events.clone()
    }

    pub fn stats(&self) -> TrackStats {
        self.lock().stats.clone()
    }

    pub fn update_stats(&self, f: impl FnOnce(&mut TrackStats)) {
        f(&mut self.lock().stats);
    }
}

/// Milliseconds since the Unix epoch (0 if the clock is before 1970).
pub fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_and_stats_are_shared_between_clones() {
        let a = Diagnostics::new();
        let b = a.clone();
        a.push(Track::Mic, CaptureEventKind::GapFilled { seconds: 0.5 });
        b.update_stats(|s| s.frames_in = 42);
        assert_eq!(b.events().len(), 1);
        assert_eq!(a.stats().frames_in, 42);
    }

    #[test]
    fn event_serializes_flat() {
        let ev = CaptureEvent {
            at_unix_ms: 1,
            track: Track::System,
            kind: CaptureEventKind::DeviceLost {
                reason: "unplugged".into(),
            },
        };
        let json = serde_json::to_value(&ev).unwrap();
        assert_eq!(json["kind"], "device_lost");
        assert_eq!(json["track"], "system");
        assert_eq!(json["reason"], "unplugged");
    }
}
