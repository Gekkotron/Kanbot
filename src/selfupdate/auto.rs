//! Updating by itself when idle (Settings › "Update automatically when idle"): the
//! existing update flow starts only when automation is not paused, the running build is
//! behind `origin/main`, no worker and no review job runs (a merge runs inside its review
//! job), no update runs, the last one is [`MIN_GAP`] old, and the last one did not fail
//! with the source checkout as it still is.

use std::time::Duration;

/// The shortest time between two updates: since this server started, or since the last
/// update it started.
pub const MIN_GAP: Duration = Duration::from_secs(30 * 60);
const PAUSED: &str = "automation is paused";
const FAILED: &str = "the last update failed and the checkout has not changed since";

/// What the automatic update looks at, read once per tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moment {
    /// The `auto_update` setting.
    pub enabled: bool,
    /// Automation is paused from the header (`automation_paused`).
    pub paused: bool,
    /// Commits on `origin/main` the running build lacks; `None` when unknown.
    pub behind: Option<i64>,
    /// An update started by this server still runs.
    pub update_running: bool,
    /// The last update installed a build but restarted nothing (no service): running it
    /// again would only build the same thing.
    pub installed: bool,
    /// Workers in state `running`.
    pub workers: i64,
    /// Command jobs (reviews, with their merge) in state `running`.
    pub jobs: i64,
    /// Since this server started or last started an update, whichever is later.
    pub since_last: Duration,
    /// The last update (automatic or by hand) failed, and the source checkout's branch and
    /// commit are still what they were when the failure was seen.
    pub failed_here: bool,
}

/// `None` when the update should start now; else why it waits.
pub fn refusal(m: &Moment) -> Option<&'static str> {
    if !m.enabled {
        return Some("automatic updates are off");
    }
    if m.paused {
        return Some(PAUSED);
    }
    match m.behind {
        None => return Some("how far main is ahead is unknown"),
        Some(n) if n <= 0 => return Some("the running build is up to date"),
        Some(_) => {}
    }
    if m.update_running {
        return Some("an update is running");
    }
    if m.installed {
        return Some("the last update is installed; restart kanbot to run it");
    }
    if m.jobs > 0 {
        return Some("a review is running");
    }
    if m.workers > 0 {
        return Some("a worker is running");
    }
    if m.since_last < MIN_GAP {
        return Some("the last update was less than 30 min ago");
    }
    if m.failed_here {
        return Some(FAILED);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle() -> Moment {
        Moment {
            enabled: true,
            paused: false,
            behind: Some(3),
            update_running: false,
            installed: false,
            workers: 0,
            jobs: 0,
            since_last: MIN_GAP,
            failed_here: false,
        }
    }

    #[test]
    fn idle_and_behind_updates() {
        assert_eq!(refusal(&idle()), None);
    }

    #[test]
    fn refuses_while_a_review_job_runs() {
        let m = Moment { jobs: 1, ..idle() };
        assert_eq!(refusal(&m), Some("a review is running"));
    }

    #[test]
    fn refuses_while_a_worker_runs() {
        let m = Moment {
            workers: 2,
            ..idle()
        };
        assert_eq!(refusal(&m), Some("a worker is running"));
    }

    #[test]
    fn refuses_when_off_up_to_date_or_unknown() {
        let off = Moment {
            enabled: false,
            ..idle()
        };
        assert_eq!(refusal(&off), Some("automatic updates are off"));
        let current = Moment {
            behind: Some(0),
            ..idle()
        };
        assert_eq!(refusal(&current), Some("the running build is up to date"));
        let unknown = Moment {
            behind: None,
            ..idle()
        };
        assert_eq!(refusal(&unknown), Some("how far main is ahead is unknown"));
    }

    #[test]
    fn refuses_during_an_update_and_within_thirty_minutes_of_the_last() {
        let running = Moment {
            update_running: true,
            ..idle()
        };
        assert_eq!(refusal(&running), Some("an update is running"));
        let recent = Moment {
            since_last: MIN_GAP - Duration::from_secs(1),
            ..idle()
        };
        assert_eq!(
            refusal(&recent),
            Some("the last update was less than 30 min ago")
        );
    }

    #[test]
    fn does_not_build_again_what_waits_for_a_restart() {
        let m = Moment {
            installed: true,
            ..idle()
        };
        assert_eq!(
            refusal(&m),
            Some("the last update is installed; restart kanbot to run it")
        );
    }

    #[test]
    fn does_not_retry_a_failed_update_while_the_checkout_is_unchanged() {
        let m = Moment {
            failed_here: true,
            ..idle()
        };
        assert_eq!(
            refusal(&m),
            Some("the last update failed and the checkout has not changed since")
        );
    }

    #[test]
    fn never_updates_while_automation_is_paused() {
        let m = Moment {
            paused: true,
            ..idle()
        };
        assert_eq!(refusal(&m), Some("automation is paused"));
        // Off still wins: the setting is the first thing the person looks at.
        let off = Moment {
            enabled: false,
            ..m
        };
        assert_eq!(refusal(&off), Some("automatic updates are off"));
    }
}
