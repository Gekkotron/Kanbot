//! Review & merge (docs/ARCHITECTURE.md, "Sync, cleanup, review"; docs/BEHAVIOR.md, A.2).
//!
//! Two halves share this module. The job `kanbot review <card> <button|auto>` ([`flow`] and
//! its siblings, started by [`cli`]) reviews a card's pull request with a headless claude and
//! merges it when clean. The server side ([`queue`], [`auto`], [`hooks`]) queues those jobs
//! (one per card, FIFO, capped by `max_reviewers`), starts them in their own session and
//! re-attaches to them after a restart. Everything outside the process goes through
//! [`crate::ext::Cmd`], so tests use a fake.

pub mod auto;
pub mod board;
pub mod ci;
pub mod cli;
pub mod config;
pub mod core;
pub mod deps;
pub mod fix;
pub mod flow;
pub mod hooks;
pub mod merge;
pub mod queue;
pub mod recheck;
pub mod requeue;
pub mod retry;
pub mod serve;
pub mod start;

pub use config::ReviewConfig;

#[cfg(test)]
pub(crate) mod fixture;
#[cfg(test)]
pub(crate) mod testutil;

/// Key of the job queue and the run counters in `command_jobs` and `command_runs`.
pub const REVIEW_KEY: &str = "builtin:review";
/// Key of the `rule_firings` dedupe of automatic reviews (anchor: the card's `moved_at`).
pub const AUTO_KEY: &str = "builtin:review-auto";
/// `command_jobs.rule_name`, as the board shows it.
pub const REVIEW_RULE: &str = "review";
/// Runs of a card before the queue blocks it instead of starting another.
pub const REVIEW_MAX_RUNS: i64 = 3;

/// Who asked for the review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A human clicked Review & merge.
    Button,
    /// Auto-merge: the sensitive-file gate applies.
    Auto,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Button => "button",
            Mode::Auto => "auto",
        }
    }

    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "button" => Some(Mode::Button),
            "auto" => Some(Mode::Auto),
            _ => None,
        }
    }
}
