//! Injectable clocks. The pipeline never sleeps: it reads the time from a
//! [`Clock`] so tests and simulations can drive time deterministically.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Monotonic time source, counted from an arbitrary origin.
pub trait Clock: Send + Sync {
    fn now(&self) -> Duration;
}

/// Wall clock, origin at creation.
#[derive(Debug, Clone, Copy)]
pub struct SystemClock {
    start: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.start.elapsed()
    }
}

/// Simulated clock, shared by clones, advanced explicitly (microsecond
/// resolution). Never goes backwards.
#[derive(Debug, Clone, Default)]
pub struct SimClock {
    micros: Arc<AtomicU64>,
}

impl SimClock {
    pub fn new() -> Self {
        Self::default()
    }

    /// Moves the clock forward by `d`.
    pub fn advance(&self, d: Duration) {
        self.micros.fetch_add(as_micros(d), Ordering::SeqCst);
    }

    /// Moves the clock to `t` if it is later than the current time.
    pub fn advance_to(&self, t: Duration) {
        self.micros.fetch_max(as_micros(t), Ordering::SeqCst);
    }

    /// Current time in seconds.
    pub fn secs(&self) -> f64 {
        self.now().as_secs_f64()
    }
}

fn as_micros(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

impl Clock for SimClock {
    fn now(&self) -> Duration {
        Duration::from_micros(self.micros.load(Ordering::SeqCst))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sim_clock_is_shared_and_monotonic() {
        let c = SimClock::new();
        let c2 = c.clone();
        c.advance(Duration::from_millis(250));
        assert_eq!(c2.now(), Duration::from_millis(250));
        c2.advance_to(Duration::from_millis(100));
        assert_eq!(c.now(), Duration::from_millis(250));
        c2.advance_to(Duration::from_secs(1));
        assert_eq!(c.secs(), 1.0);
    }
}
