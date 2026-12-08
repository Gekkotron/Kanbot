//! Back-off after a failed start (docs/BEHAVIOR.md, A.1.8, step 4): a card whose start
//! failed is left alone for [`WINDOW`], and after [`MAX_FAILURES`] failures in a row it is
//! blocked instead of retried. In memory only: a restart forgets it, which is fine because
//! the next failure starts the count again.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a card is skipped after a failed start.
pub const WINDOW: Duration = Duration::from_secs(10 * 60);
/// Failures in a row that block the card.
pub const MAX_FAILURES: u32 = 3;

#[derive(Debug)]
pub struct Backoff {
    window: Duration,
    cards: Mutex<HashMap<String, (u32, Instant)>>,
}

impl Default for Backoff {
    fn default() -> Self {
        Backoff::new(WINDOW)
    }
}

impl Backoff {
    pub fn new(window: Duration) -> Self {
        Backoff {
            window,
            cards: Mutex::default(),
        }
    }

    /// Whether the card failed recently enough to be left alone.
    pub fn skip(&self, card_id: &str) -> bool {
        let cards = self.cards.lock().unwrap_or_else(|e| e.into_inner());
        cards
            .get(card_id)
            .is_some_and(|(_, at)| at.elapsed() < self.window)
    }

    /// Count one more failure; returns the failures in a row.
    pub fn record_failure(&self, card_id: &str) -> u32 {
        let mut cards = self.cards.lock().unwrap_or_else(|e| e.into_inner());
        let entry = cards
            .entry(card_id.to_string())
            .or_insert((0, Instant::now()));
        *entry = (entry.0 + 1, Instant::now());
        entry.0
    }

    /// The card started (or was blocked): forget its failures.
    pub fn clear(&self, card_id: &str) {
        self.cards
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(card_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_opens_the_window_and_counts_in_a_row() {
        let b = Backoff::default();
        assert!(!b.skip("T-1"));
        assert_eq!(b.record_failure("T-1"), 1);
        assert!(b.skip("T-1"));
        assert!(!b.skip("T-2"), "per card");
        assert_eq!(b.record_failure("T-1"), 2);
        b.clear("T-1");
        assert!(!b.skip("T-1"));
        assert_eq!(b.record_failure("T-1"), 1, "the count starts again");
    }

    #[test]
    fn the_window_ends() {
        let b = Backoff::new(Duration::ZERO);
        b.record_failure("T-1");
        assert!(!b.skip("T-1"));
    }
}
