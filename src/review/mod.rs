//! Review & merge (docs/ARCHITECTURE.md, "Sync, cleanup, review"; docs/BEHAVIOR.md, A.2).
//!
//! Two halves share this module. The job `kanbot review <card> <button|auto>` ([`flow`] and
//! its siblings, started by [`cli`]) reviews a card's pull request with a headless claude and
//! merges it when clean. The server side ([`queue`], [`auto`], [`hooks`]) queues those jobs
//! (one per card, FIFO, capped by `max_reviewers`), starts them in their own session and
//! re-attaches to them after a restart. Everything outside the process goes through
//! [`crate::ext::Cmd`], so tests use a fake.

mod account;
pub mod again;
pub mod auto;
pub mod board;
mod checkout_sweep;
pub mod ci;
pub mod cli;
pub mod clock;
pub mod config;
pub mod core;
pub mod deps;
pub mod described;
pub mod fix;
pub mod flow;
mod followup;
pub mod hooks;
mod job_env;
pub mod manual;
pub mod merge;
pub mod merged;
pub mod ondemand;
pub mod queue;
mod queue_gates;
pub mod recheck;
pub mod red_ci;
pub mod requeue;
pub mod rereview;
pub mod retry;
pub mod reviewer;
pub mod serve;
pub mod start;
mod usage_log;
pub mod waiting;

pub use config::ReviewConfig;

#[cfg(test)]
pub(crate) mod fixture;
#[cfg(test)]
pub(crate) mod testutil;
#[cfg(test)]
mod testutil_actions;
#[cfg(test)]
mod testutil_board;

/// Key of the job queue and the run counters in `command_jobs` and `command_runs`.
pub const REVIEW_KEY: &str = "builtin:review";
/// Key of the `rule_firings` dedupe of automatic reviews (anchor: the card's `moved_at`).
pub const AUTO_KEY: &str = "builtin:review-auto";
/// `command_jobs.rule_name`, as the board shows it.
pub const REVIEW_RULE: &str = "review";
/// Runs of a card before the queue blocks it instead of starting another.
pub const REVIEW_MAX_RUNS: i64 = 3;

/// Who asked for the review, and how far it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A human clicked Review & merge.
    Button,
    /// Auto-merge: the sensitive-file gate applies.
    Auto,
    /// A human asked for one review and its findings comment: no fix, no merge.
    ReviewOnly,
    /// A human asked for one fix round on their own brief: no review, no merge.
    Fix,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Button => "button",
            Mode::Auto => "auto",
            Mode::ReviewOnly => "review",
            Mode::Fix => "fix",
        }
    }

    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "button" => Some(Mode::Button),
            "auto" => Some(Mode::Auto),
            "review" => Some(Mode::ReviewOnly),
            "fix" => Some(Mode::Fix),
            _ => None,
        }
    }

    /// One review or one fix asked for by hand: the run never merges and never moves the
    /// card, and the card need not be in Testing (the route decides that).
    pub fn on_demand(self) -> bool {
        matches!(self, Mode::ReviewOnly | Mode::Fix)
    }
}

/// The brief of a `fix` run, written by the server before the job starts:
/// `<runs dir>/<card>/fix-brief.md`. The runner moves it into its run dir.
pub fn pending_brief_path(runs_dir: &std::path::Path, card: &str) -> std::path::PathBuf {
    runs_dir.join(card).join(FIX_BRIEF_FILE)
}

/// File name of a fix brief, pending and in the run dir.
pub const FIX_BRIEF_FILE: &str = "fix-brief.md";

#[cfg(test)]
mod mode_tests {
    use super::Mode;

    #[test]
    fn every_mode_round_trips_and_only_review_and_fix_are_on_demand() {
        for m in [Mode::Button, Mode::Auto, Mode::ReviewOnly, Mode::Fix] {
            assert_eq!(Mode::parse(m.as_str()), Some(m));
        }
        assert_eq!(Mode::parse("merge"), None);
        assert!(Mode::ReviewOnly.on_demand() && Mode::Fix.on_demand());
        assert!(!Mode::Button.on_demand() && !Mode::Auto.on_demand());
    }
}
