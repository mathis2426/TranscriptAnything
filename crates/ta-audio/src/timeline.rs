//! Keeps a capture track aligned with the wall clock.
//!
//! Every track is laid on a timeline that starts when the source starts
//! (t = 0) and advances by the duration of the audio it carries. The wall
//! clock (`Instant`, i.e. QueryPerformanceCounter on Windows) is the common
//! reference of all tracks. Three mechanisms keep the timeline on it:
//!
//! 1. **Gap fill** — when audio is missing (WASAPI loopback delivers nothing
//!    while nothing plays, a device is reopened, the thread stalled), silence
//!    is inserted so the next block lands at its real time.
//! 2. **Idle fill** — while no data arrives at all, silence is emitted so the
//!    track keeps advancing in real time (live consumers and the other track
//!    stay in step).
//! 3. **Clock drift correction** — device crystals deviate from the wall clock
//!    by tens to hundreds of ppm (≈ 0.2 s per 30 min). The arrival lag of each
//!    block is measured; its minimum per window is a low-jitter estimate of the
//!    clock offset, and a proportional controller nudges the resampling ratio
//!    to cancel the trend.
//!
//! This module is pure logic (time is passed in), so it is unit tested
//! without audio hardware.

/// Tuning of [`TrackTimeline`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimelineConfig {
    /// Missing audio longer than this (seconds) inside a stream is filled
    /// with silence. Shorter deviations are left to the drift controller.
    pub gap_threshold: f64,
    /// Start emitting silence after this long without data (seconds).
    pub idle_after: f64,
    /// While idle, stay this far (seconds) behind "now" so audio still in
    /// flight is not overwritten by silence.
    pub idle_margin: f64,
    /// Window (seconds) over which the minimum arrival lag is measured.
    pub window: f64,
    /// Time constant (seconds) of the drift controller: an offset of `e`
    /// seconds is corrected at a rate of `e / tau`.
    pub tau: f64,
    /// Largest correction applied, in ppm.
    pub max_correction_ppm: f64,
}

impl Default for TimelineConfig {
    fn default() -> Self {
        Self {
            gap_threshold: 0.2,
            idle_after: 0.15,
            idle_margin: 0.02,
            window: 2.0,
            tau: 30.0,
            max_correction_ppm: 2_000.0,
        }
    }
}

/// What to do with an incoming block.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BlockDecision {
    /// Native frames of silence to insert before the block.
    pub fill_frames: usize,
    /// Native frames to drop from the start of the block.
    pub skip_frames: usize,
    /// New relative resampling ratio, when it changed.
    pub rate_adjust: Option<f64>,
}

/// Timeline state of one track. Times are seconds since the source started.
#[derive(Debug, Clone)]
pub struct TrackTimeline {
    cfg: TimelineConfig,
    /// Seconds of audio committed to the timeline.
    pos: f64,
    /// Arrival lag considered "on time" (minimum lag of the first window).
    target: f64,
    calibrated: bool,
    /// Next block is at a discontinuity (start, after idle fill, after a
    /// device change): align it exactly instead of using `gap_threshold`.
    boundary: bool,
    rate_adjust: f64,
    window_start: Option<f64>,
    window_min: f64,
}

impl TrackTimeline {
    pub fn new(cfg: TimelineConfig) -> Self {
        Self {
            cfg,
            pos: 0.0,
            target: 0.0,
            calibrated: false,
            boundary: true,
            rate_adjust: 1.0,
            window_start: None,
            window_min: f64::INFINITY,
        }
    }

    /// Seconds of audio committed so far.
    pub fn position(&self) -> f64 {
        self.pos
    }

    /// Current relative ratio correction.
    pub fn rate_adjust(&self) -> f64 {
        self.rate_adjust
    }

    /// Arrival lag considered on time (seconds).
    pub fn target_lag(&self) -> f64 {
        self.target
    }

    /// Declares a discontinuity (device reopened): the next block is aligned
    /// exactly and the latency of the new device is re-calibrated.
    pub fn mark_boundary(&mut self) {
        self.boundary = true;
        self.calibrated = false;
        self.window_start = None;
        self.window_min = f64::INFINITY;
    }

    fn seconds_per_frame(&self, rate: u32) -> f64 {
        self.rate_adjust / f64::from(rate)
    }

    /// Handles a block of `frames` native frames at `rate` Hz whose last frame
    /// arrived at `now`, and commits it to the timeline.
    pub fn on_block(&mut self, now: f64, frames: usize, rate: u32) -> BlockDecision {
        let mut decision = BlockDecision::default();
        if frames == 0 || rate == 0 {
            return decision;
        }
        let spf = self.seconds_per_frame(rate);
        let block = frames as f64 * spf;
        // How much audio is missing before this block (negative: ahead).
        let gap = now - block - self.pos - self.target;

        let threshold = if self.boundary {
            0.0
        } else {
            self.cfg.gap_threshold
        };
        if gap > threshold {
            decision.fill_frames = (gap / spf).round() as usize;
        } else if gap < -self.cfg.gap_threshold {
            decision.skip_frames = ((-gap / spf).round() as usize).min(frames);
        }
        self.boundary = false;
        self.pos += (decision.fill_frames as f64 - decision.skip_frames as f64) * spf + block;

        // Arrival lag of the block end, after alignment.
        let lag = now - self.pos;
        decision.rate_adjust = self.update_controller(now, lag);
        decision
    }

    /// Called when no data arrived recently. Returns the native frames of
    /// silence to emit now (already committed to the timeline).
    pub fn on_idle(&mut self, now: f64, rate: u32) -> usize {
        if rate == 0 {
            return 0;
        }
        let behind = now - self.pos - self.target;
        if behind <= self.cfg.idle_after {
            return 0;
        }
        let spf = self.seconds_per_frame(rate);
        let frames = ((behind - self.cfg.idle_margin) / spf).floor().max(0.0) as usize;
        self.pos += frames as f64 * spf;
        self.boundary = true;
        frames
    }

    fn update_controller(&mut self, now: f64, lag: f64) -> Option<f64> {
        let start = *self.window_start.get_or_insert(now);
        self.window_min = self.window_min.min(lag);
        if now - start < self.cfg.window {
            return None;
        }
        let min = self.window_min;
        self.window_start = Some(now);
        self.window_min = f64::INFINITY;
        if !self.calibrated {
            self.target = min;
            self.calibrated = true;
            return None;
        }
        let error = min - self.target;
        let max = self.cfg.max_correction_ppm * 1e-6;
        let adjust = 1.0 + (error / self.cfg.tau).clamp(-max, max);
        if (adjust - self.rate_adjust).abs() < 1e-7 {
            return None;
        }
        self.rate_adjust = adjust;
        Some(adjust)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const BLOCK: usize = 480; // 10 ms

    fn cfg() -> TimelineConfig {
        TimelineConfig::default()
    }

    #[test]
    fn first_block_is_placed_at_its_arrival_time() {
        let mut t = TrackTimeline::new(cfg());
        // First 10 ms block arrives 300 ms after start: 290 ms of silence first.
        let d = t.on_block(0.300, BLOCK, RATE);
        assert_eq!(d.fill_frames, (0.290 * 48_000.0_f64).round() as usize);
        assert!((t.position() - 0.300).abs() < 1e-9);
    }

    #[test]
    fn steady_stream_with_jitter_is_not_filled() {
        let mut t = TrackTimeline::new(cfg());
        let mut filled = 0;
        for i in 1..=1_000 {
            let jitter = if i % 7 == 0 { 0.008 } else { 0.0 };
            let d = t.on_block(i as f64 * 0.010 + jitter, BLOCK, RATE);
            if i > 1 {
                filled += d.fill_frames + d.skip_frames;
            }
        }
        assert_eq!(filled, 0);
        assert!((t.position() - 10.0).abs() < 1e-6);
    }

    #[test]
    fn silence_gap_is_filled() {
        let mut t = TrackTimeline::new(cfg());
        for i in 1..=100 {
            t.on_block(i as f64 * 0.010, BLOCK, RATE);
        }
        // Nothing for 2 s (loopback with nothing playing), then data again.
        let d = t.on_block(3.010, BLOCK, RATE);
        assert!((d.fill_frames as f64 / 48_000.0 - 2.0).abs() < 0.001);
        assert!((t.position() - 3.010).abs() < 1e-6);
    }

    #[test]
    fn idle_fill_keeps_track_advancing_then_realigns() {
        let mut t = TrackTimeline::new(cfg());
        for i in 1..=100 {
            t.on_block(i as f64 * 0.010, BLOCK, RATE);
        }
        // Not yet idle.
        assert_eq!(t.on_idle(1.10, RATE), 0);
        // 1 s later: silence up to now - margin.
        let frames = t.on_idle(2.0, RATE);
        assert!(
            (t.position() - (2.0 - 0.02)).abs() < 1e-4,
            "{}",
            t.position()
        );
        assert!(frames > 0);
        // Data resumes: the 20 ms margin is closed exactly (boundary).
        let d = t.on_block(2.010, BLOCK, RATE);
        assert!((d.fill_frames as f64 / 48_000.0 - 0.020).abs() < 1e-4);
        assert!((t.position() - 2.010).abs() < 1e-6);
    }

    #[test]
    fn idle_before_first_block_starts_at_zero() {
        let mut t = TrackTimeline::new(cfg());
        let frames = t.on_idle(1.0, RATE);
        assert_eq!(frames, ((1.0 - 0.02) * 48_000.0_f64).floor() as usize);
    }

    #[test]
    fn backlog_is_not_mistaken_for_a_gap() {
        let mut t = TrackTimeline::new(cfg());
        for i in 1..=100 {
            t.on_block(i as f64 * 0.010, BLOCK, RATE);
        }
        // Thread stalled 500 ms, then drains 500 ms of buffered audio at once.
        let d = t.on_block(1.500, BLOCK * 50, RATE);
        assert_eq!(d.fill_frames, 0);
        assert_eq!(d.skip_frames, 0);
    }

    #[test]
    fn running_ahead_drops_audio() {
        let mut t = TrackTimeline::new(cfg());
        for i in 1..=10 {
            t.on_block(i as f64 * 0.010, BLOCK, RATE);
        }
        // A burst of 1 s of audio arriving in 10 ms: impossible, drop excess.
        let d = t.on_block(0.110, BLOCK * 100, RATE);
        assert!(d.skip_frames > 0);
        assert!(t.position() <= 0.110 + 0.2 + 1e-9);
    }

    /// Simulates a device whose clock runs `ppm` fast against the wall clock
    /// and checks that the controller keeps the timeline within a few ms.
    fn simulate_drift(ppm: f64) -> (f64, f64) {
        let mut t = TrackTimeline::new(cfg());
        let device_period = 0.010 / (1.0 + ppm * 1e-6); // wall time per block
        let mut now = 0.0;
        let mut worst_late: f64 = 0.0;
        let total_blocks = 30 * 60 * 100; // 30 minutes
        let mut final_lag = 0.0;
        for i in 0..total_blocks {
            now += device_period;
            // Deterministic jitter 0..5 ms.
            let jitter = ((i * 7919) % 6) as f64 * 0.001;
            t.on_block(now + jitter, BLOCK, RATE);
            let lag = now - t.position() - t.target_lag();
            if i > 100 * 60 {
                worst_late = worst_late.max(lag.abs());
            }
            final_lag = lag;
        }
        (worst_late, final_lag)
    }

    #[test]
    fn drift_of_200_ppm_is_corrected_over_30_minutes() {
        // Without correction, 200 ppm over 30 min is 360 ms.
        for ppm in [200.0, -200.0, 50.0] {
            let (worst, last) = simulate_drift(ppm);
            assert!(worst < 0.015, "{ppm} ppm: worst {worst}");
            assert!(last.abs() < 0.015, "{ppm} ppm: final {last}");
        }
    }

    #[test]
    fn boundary_recalibrates() {
        let mut t = TrackTimeline::new(cfg());
        for i in 1..=300 {
            t.on_block(i as f64 * 0.010, BLOCK, RATE);
        }
        t.mark_boundary();
        // New device delivers 50 ms later than expected: filled exactly.
        let d = t.on_block(3.060, BLOCK, RATE);
        assert!((d.fill_frames as f64 / 48_000.0 - 0.050).abs() < 1e-3);
    }
}
