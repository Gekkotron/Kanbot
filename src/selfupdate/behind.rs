//! How far the running build is behind `origin/main` of the checkout it updates from
//! (`GET /api/system/update`, `behind`). `git fetch` runs at most every [`FETCH_EVERY`],
//! best effort: a failure is reported, never raised.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::domain::time::now_iso;
use crate::ext::Cmd;
use crate::ext::git;

/// The shortest time between two `git fetch` attempts.
pub const FETCH_EVERY: Duration = Duration::from_secs(10 * 60);
/// How long the status route reuses a count before counting again.
pub const COUNT_FRESH: Duration = Duration::from_secs(60);
const REMOTE: &str = "origin";
const BRANCH: &str = "main";
const MAIN: &str = "origin/main";
const NO_COMMIT: &str = "this build does not know its commit";

/// The running build against `origin/main`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Drift {
    /// Commits on `origin/main` the running build does not have; `None` when unknown.
    pub behind: Option<i64>,
    /// The `origin/main` commit counted against.
    pub main: Option<String>,
    /// Why the count is unknown, or why the last fetch failed.
    pub error: Option<String>,
}

/// Count `commit..origin/main` in `repo`, as `origin/main` stands now.
pub fn count(cmd: &dyn Cmd, path: &str, repo: &Path, commit: Option<&str>) -> Drift {
    let Some(commit) = commit else {
        return Drift {
            error: Some(NO_COMMIT.into()),
            ..Drift::default()
        };
    };
    let main = match git::resolve(cmd, path, repo, MAIN) {
        Ok(m) => m,
        Err(e) => {
            return Drift {
                error: Some(e),
                ..Drift::default()
            };
        }
    };
    let counted = git::count_between(cmd, path, repo, commit, &main);
    Drift {
        behind: counted.as_ref().ok().copied(),
        main: Some(main),
        error: counted.err(),
    }
}

#[derive(Debug, Default)]
struct State {
    /// The last fetch attempt.
    tried: Option<Instant>,
    /// When the last fetch attempt ended, as the board shows it.
    checked_at: Option<String>,
    fetch_error: Option<String>,
    counted: Option<(Instant, Drift)>,
    /// Fetch attempts that ended: a count started before one is not kept.
    fetches: u64,
}

/// The fetch throttle and the last count, shared by the status route and the update tick.
#[derive(Debug, Default)]
pub struct Behind {
    state: Mutex<State>,
}

impl Behind {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `git fetch origin main` unless one was tried less than [`FETCH_EVERY`] before `now`;
    /// whether it tried. A failure is kept for [`Behind::drift`].
    pub fn fetch_if_due(&self, cmd: &dyn Cmd, path: &str, repo: &Path, now: Instant) -> bool {
        {
            let mut st = self.lock();
            if st
                .tried
                .is_some_and(|t| now.saturating_duration_since(t) < FETCH_EVERY)
            {
                return false;
            }
            st.tried = Some(now);
        }
        let fetched = git::fetch(cmd, path, repo, REMOTE, BRANCH);
        if let Err(e) = &fetched {
            tracing::info!("update: cannot fetch {MAIN}: {e}");
        }
        let mut st = self.lock();
        st.checked_at = Some(now_iso());
        st.fetch_error = fetched.err();
        st.counted = None;
        st.fetches += 1;
        true
    }

    /// When the last fetch attempt ended (`None`: none yet).
    pub fn checked_at(&self) -> Option<String> {
        self.lock().checked_at.clone()
    }

    /// The drift, counted again when the last count is `max_age` old. A count that
    /// worked still carries the last fetch error. A count that a fetch overtook is
    /// returned but not kept, so the next caller counts the fetched `origin/main`.
    pub fn drift(
        &self,
        cmd: &dyn Cmd,
        path: &str,
        repo: &Path,
        commit: Option<&str>,
        now: Instant,
        max_age: Duration,
    ) -> Drift {
        let (cached, fetches) = {
            let st = self.lock();
            (st.counted.clone(), st.fetches)
        };
        let mut d = match cached {
            Some((at, d)) if now.saturating_duration_since(at) < max_age => d,
            _ => {
                let d = count(cmd, path, repo, commit);
                let mut st = self.lock();
                if st.fetches == fetches {
                    st.counted = Some((now, d.clone()));
                }
                d
            }
        };
        if d.error.is_none() {
            d.error = self.lock().fetch_error.clone();
        }
        d
    }
}

#[cfg(test)]
#[path = "behind_tests.rs"]
mod tests;
