//! Quiet retries of a worktree cleanup that failed on a transient `se` error
//! (docs/BEHAVIOR.md, A.1.7): such a failure is not recorded and not commented. The cleanup
//! is tried again after [`FIRST_DELAY_SECS`], doubling each time, and only the
//! [`MAX_TRIES`]th failure in a row is recorded as `failed` and asks for a hand cleanup.
//! In memory only: a restart forgets the count, and the next failure starts it again.

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};

use crate::domain::time::parse_iso;

/// Wait after the first transient failure; each further failure doubles it.
pub const FIRST_DELAY_SECS: i64 = 120;
/// Transient failures in a row that make the cleanup `failed`.
pub const MAX_TRIES: u32 = 5;

/// What to do with a transient failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Say nothing, try again later. Holds the failures so far.
    Later(u32),
    /// Out of tries: record `failed` and ask for a hand cleanup.
    GiveUp(u32),
}

#[derive(Debug, Default)]
pub struct CleanupRetry {
    /// Worker row id -> (transient failures in a row, next try not before).
    rows: Mutex<HashMap<i64, (u32, DateTime<Utc>)>>,
}

impl CleanupRetry {
    /// Whether the worker's cleanup is waiting out its back-off at `now`.
    pub fn waiting(&self, worker: i64, now: &str) -> bool {
        let Some(now) = parse_iso(now) else {
            return false;
        };
        let rows = self.rows.lock().unwrap_or_else(|e| e.into_inner());
        rows.get(&worker).is_some_and(|(_, next)| now < *next)
    }

    /// Count one more transient failure at `now`.
    pub fn failed(&self, worker: i64, now: &str) -> Verdict {
        let mut rows = self.rows.lock().unwrap_or_else(|e| e.into_inner());
        let tries = rows.get(&worker).map_or(0, |(n, _)| *n) + 1;
        if tries >= MAX_TRIES {
            rows.remove(&worker);
            return Verdict::GiveUp(tries);
        }
        let delay = Duration::seconds(FIRST_DELAY_SECS << (tries - 1));
        let next = parse_iso(now).map_or(DateTime::<Utc>::MIN_UTC, |t| t + delay);
        rows.insert(worker, (tries, next));
        Verdict::Later(tries)
    }

    /// The cleanup came to a result: forget its failures.
    pub fn clear(&self, worker: i64) {
        self.rows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&worker);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: &str = "2026-12-10T08:00:00+00:00";

    #[test]
    fn failures_back_off_doubling_then_give_up() {
        let r = CleanupRetry::default();
        assert!(!r.waiting(7, T0));
        assert_eq!(r.failed(7, T0), Verdict::Later(1));
        assert!(r.waiting(7, "2026-12-10T08:01:59+00:00"));
        assert!(!r.waiting(7, "2026-12-10T08:02:00+00:00"));
        assert!(!r.waiting(8, T0), "per worker");
        assert_eq!(r.failed(7, "2026-12-10T08:02:00+00:00"), Verdict::Later(2));
        assert!(r.waiting(7, "2026-12-10T08:05:59+00:00"));
        assert!(!r.waiting(7, "2026-12-10T08:06:00+00:00"));
        assert_eq!(r.failed(7, T0), Verdict::Later(3));
        assert_eq!(r.failed(7, T0), Verdict::Later(4));
        assert_eq!(r.failed(7, T0), Verdict::GiveUp(MAX_TRIES));
        assert!(!r.waiting(7, T0), "given up: the count starts again");
        assert_eq!(r.failed(7, T0), Verdict::Later(1));
    }

    #[test]
    fn clear_forgets_the_failures() {
        let r = CleanupRetry::default();
        r.failed(1, T0);
        r.clear(1);
        assert!(!r.waiting(1, T0));
        assert_eq!(r.failed(1, T0), Verdict::Later(1));
    }
}
