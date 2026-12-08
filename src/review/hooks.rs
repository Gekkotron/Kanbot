//! The review's half of the board's [`Hooks`]: automatic reviews, the GitHub CI check and
//! the reviewer limit. The autopilot's half (`wake_dispatcher`) is composed in by
//! [`crate::hooks::Combined`].

use std::sync::Arc;

use super::queue::ReviewService;
use crate::hooks::Hooks;

pub struct ReviewHooks {
    service: Arc<ReviewService>,
}

impl ReviewHooks {
    pub fn new(service: Arc<ReviewService>) -> Self {
        ReviewHooks { service }
    }
}

impl Hooks for ReviewHooks {
    fn maybe_auto_review(&self, task_id: &str) -> bool {
        self.service.maybe_auto_review(task_id, None)
    }

    fn check_github_soon(&self, task_id: &str) {
        self.service.check_github_soon(task_id);
    }

    fn apply_review_limit(&self, _limit: i64) {
        // The limit is stored before the hook runs; the queue reads it from there.
        self.service.apply_limit();
    }
}
