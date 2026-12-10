//! The machine's load: the 1-minute load average and the CPU count. The load hold
//! (`crate::load`) reads them through [`LoadAvg`], so tests use [`FakeLoad`].

use std::sync::Mutex;

/// Where the load comes from.
pub trait LoadAvg: Send + Sync {
    /// The 1-minute load average; `None` when it cannot be read.
    fn one_minute(&self) -> Option<f64>;
    /// The logical CPUs; at least 1.
    fn cpus(&self) -> i64;
}

/// The running system: `getloadavg(3)` (macOS and Linux) and the available parallelism.
pub struct SystemLoad;

impl LoadAvg for SystemLoad {
    fn one_minute(&self) -> Option<f64> {
        let mut avg = [0f64; 3];
        // SAFETY: `avg` holds 3 doubles and we ask for at most 3.
        let n = unsafe { libc::getloadavg(avg.as_mut_ptr(), 3) };
        (n >= 1 && avg[0].is_finite() && avg[0] >= 0.0).then_some(avg[0])
    }

    fn cpus(&self) -> i64 {
        std::thread::available_parallelism()
            .map(|n| i64::try_from(n.get()).unwrap_or(1))
            .unwrap_or(1)
    }
}

/// A load set by the test.
pub struct FakeLoad {
    load: Mutex<Option<f64>>,
    cpus: i64,
}

impl FakeLoad {
    pub fn new(load: Option<f64>, cpus: i64) -> Self {
        FakeLoad {
            load: Mutex::new(load),
            cpus,
        }
    }

    pub fn set(&self, load: Option<f64>) {
        *self.load.lock().unwrap_or_else(|e| e.into_inner()) = load;
    }
}

impl LoadAvg for FakeLoad {
    fn one_minute(&self) -> Option<f64> {
        *self.load.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn cpus(&self) -> i64 {
        self.cpus
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_load_reads() {
        let load = SystemLoad.one_minute().expect("getloadavg answers");
        assert!(load >= 0.0);
        assert!(SystemLoad.cpus() >= 1);
    }

    #[test]
    fn the_fake_answers_what_it_was_given() {
        let f = FakeLoad::new(Some(3.5), 8);
        assert_eq!(f.one_minute(), Some(3.5));
        assert_eq!(f.cpus(), 8);
        f.set(None);
        assert_eq!(f.one_minute(), None);
    }
}
