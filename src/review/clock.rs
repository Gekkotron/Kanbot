//! Time for the review runner, so tests need not wait.

use std::time::Instant;

/// Time, so tests need not wait.
pub trait Clock {
    /// Seconds since some fixed point.
    fn now(&self) -> f64;
    fn sleep(&self, secs: f64);
}

pub struct RealClock(Instant);

impl RealClock {
    pub fn new() -> Self {
        RealClock(Instant::now())
    }
}

impl Default for RealClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for RealClock {
    fn now(&self) -> f64 {
        self.0.elapsed().as_secs_f64()
    }

    fn sleep(&self, secs: f64) {
        std::thread::sleep(std::time::Duration::from_secs_f64(secs));
    }
}
