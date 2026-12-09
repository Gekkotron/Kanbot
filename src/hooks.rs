//! The seam where phases plug in: review, autopilot and GitHub polling react to board
//! events through this trait. [`NoHooks`] does nothing; the autopilot's `AutopilotHooks`
//! makes `wake_dispatcher` and `wake_sync` live and the review's `ReviewHooks` the other
//! three; [`Combined`] puts both behind the one object the board holds.

/// Reactions to board events. Every method is called from a blocking thread (a REST
/// handler's `spawn_blocking` or the history tail), so implementations may block briefly
/// but must not wait on the board's own HTTP server.
pub trait Hooks: Send + Sync {
    /// A card may be ready for an automatic review (entered Testing, its worker status
    /// changed, auto-merge was turned on). `true` when a review was submitted.
    fn maybe_auto_review(&self, _task_id: &str) -> bool {
        false
    }
    /// A PR link was added to a card that is not reviewable yet: look at GitHub soon.
    fn check_github_soon(&self, _task_id: &str) {}
    /// Something that may let the dispatcher start a worker happened (a card became
    /// Approved, autopilot was turned on).
    fn wake_dispatcher(&self) {}
    /// A person commented on a card whose worker waits: run the sync soon, so the answer
    /// reaches the worker without waiting for the 60 s pass.
    fn wake_sync(&self) {}
    /// `max_reviewers` changed: apply the new limit to the review queue.
    fn apply_review_limit(&self, _limit: i64) {}
}

/// Routes each reaction to the half that owns it: the review answers `maybe_auto_review`,
/// `check_github_soon` and `apply_review_limit`; the autopilot answers `wake_dispatcher` and
/// `wake_sync`.
pub struct Combined {
    pub review: std::sync::Arc<dyn Hooks>,
    pub dispatcher: std::sync::Arc<dyn Hooks>,
}

impl Hooks for Combined {
    fn maybe_auto_review(&self, task_id: &str) -> bool {
        self.review.maybe_auto_review(task_id)
    }

    fn check_github_soon(&self, task_id: &str) {
        self.review.check_github_soon(task_id);
    }

    fn wake_dispatcher(&self) {
        self.dispatcher.wake_dispatcher();
    }

    fn wake_sync(&self) {
        self.dispatcher.wake_sync();
    }

    fn apply_review_limit(&self, limit: i64) {
        self.review.apply_review_limit(limit);
    }
}

/// Does nothing.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoHooks;

impl Hooks for NoHooks {}
