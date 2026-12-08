//! Cards a person asked to start now (`POST /api/tasks/{id}/start`, docs/BEHAVIOR.md,
//! A.1.8): the dispatcher starts them first and ignores the caps, the hold rule and the
//! back-off window for them. In memory only, like the back-off: a restart forgets the
//! requests, and the cards stay in Approved for the normal queue.

use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard};

#[derive(Debug, Default)]
pub struct Forced {
    cards: Mutex<BTreeSet<String>>,
}

impl Forced {
    fn lock(&self) -> MutexGuard<'_, BTreeSet<String>> {
        self.cards.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ask for the card to start on the next dispatcher run.
    pub fn add(&self, card_id: &str) {
        self.lock().insert(card_id.to_string());
    }

    pub fn contains(&self, card_id: &str) -> bool {
        self.lock().contains(card_id)
    }

    /// The dispatcher is about to start the card: the request is used up. Returns whether
    /// there was one.
    pub fn take(&self, card_id: &str) -> bool {
        self.lock().remove(card_id)
    }

    /// Drop every request whose card `keep` rejects (it left Approved, or is gone).
    pub fn retain(&self, keep: impl Fn(&str) -> bool) {
        self.lock().retain(|id| keep(id));
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_used_once() {
        let f = Forced::default();
        assert!(!f.contains("T-1"));
        f.add("T-1");
        f.add("T-1");
        assert!(f.contains("T-1"));
        assert!(!f.contains("T-2"), "per card");
        assert!(f.take("T-1"));
        assert!(!f.take("T-1"), "used up");
        assert!(f.is_empty());
    }

    #[test]
    fn retain_drops_the_rejected_cards() {
        let f = Forced::default();
        f.add("T-1");
        f.add("T-2");
        f.retain(|id| id == "T-2");
        assert!(!f.contains("T-1"));
        assert!(f.contains("T-2"));
    }
}
