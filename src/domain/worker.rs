//! Worker rows: one per worker start (docs/BEHAVIOR.md, A.1.5).

use super::Invalid;
use super::pyrepr::repr_str;

/// A worker's lifecycle state, stored as text in `workers.state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WorkerState {
    Running,
    Done,
    Blocked,
    Cancelled,
}

impl WorkerState {
    pub const ALL: [WorkerState; 4] = [
        WorkerState::Running,
        WorkerState::Done,
        WorkerState::Blocked,
        WorkerState::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            WorkerState::Running => "running",
            WorkerState::Done => "done",
            WorkerState::Blocked => "blocked",
            WorkerState::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Result<Self, Invalid> {
        Self::ALL
            .into_iter()
            .find(|w| w.as_str() == s)
            .ok_or_else(|| {
                Invalid(format!(
                    "unknown worker state: {}; valid: running, done, blocked, cancelled",
                    repr_str(s)
                ))
            })
    }
}

/// Values of `workers.worktree_cleanup` once the cleanup has handled a worktree.
pub const CLEANUP_STATES: [&str; 4] = ["deleted", "closed", "failed", "gone"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_round_trip() {
        for w in WorkerState::ALL {
            assert_eq!(WorkerState::parse(w.as_str()), Ok(w));
        }
    }

    #[test]
    fn unknown_state() {
        assert_eq!(
            WorkerState::parse("paused").unwrap_err().0,
            "unknown worker state: 'paused'; valid: running, done, blocked, cancelled"
        );
    }
}
