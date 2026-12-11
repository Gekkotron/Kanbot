//! A Testing card of an Auto-merge project whose PR is not green (docs/BEHAVIOR.md, A.2.1).
//! The auto review starts on green CI, so without this a PR that conflicts with its base
//! (GitHub runs no checks then), one in a repo without CI, or one whose CI hangs would sit
//! in Testing without a word. After the GitHub sweep started no review for a card, it reads
//! the PR head and:
//! - starts the auto review at once when the PR conflicts: the run merges the base first;
//! - starts it once the head has reported no checks for [`NONE_WAIT_SECS`] (checks that are
//!   only slow to register show up within that time);
//! - comments once per head when CI stays red ([`super::red_ci`]) or pending for
//!   [`PENDING_WAIT_SECS`];
//! - comments once per head when one of the first two would start the review but it is
//!   refused ([`auto_refused_comment`]).
//!
//! Each wait is a `rule_firings` row (anchor = head sha) recording when the sweep first saw
//! that head in that state; a new head, or another state, starts it over.

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde_json::Value;

use super::auto::{AutoStart, UNREAD};
use super::queue::ReviewService;
use super::red_ci::{
    RED_BASE_KEY, RED_SAID_KEY, RED_SEEN_KEY, RED_WAIT_SECS, failing_names, red_ci_comment,
};
use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::time::parse_iso;
use crate::ext::gh::Gh;
use crate::store::{Result, command_ops, task_ops};

/// `rule_firings` key: when the sweep first saw the PR head (the anchor) with no checks.
pub const NONE_SEEN_KEY: &str = "builtin:review-ci-none";
/// How long a head reports no checks before the auto review takes it as a repo without CI.
pub const NONE_WAIT_SECS: i64 = 600;
/// `rule_firings` key: when the sweep first saw the PR head (the anchor) pending.
pub const PENDING_SEEN_KEY: &str = "builtin:review-ci-pending";
/// `rule_firings` key: the PR heads (the anchor) the pending comment was posted for.
pub const PENDING_SAID_KEY: &str = "builtin:review-ci-pending-comment";
/// How long a head stays pending before the card says so.
pub const PENDING_WAIT_SECS: i64 = 1800;

/// `rule_firings` key: the PR heads (the anchor) a refused auto review was explained for.
pub const AUTO_REFUSED_SAID_KEY: &str = "builtin:review-auto-refused-comment";
/// Why the sweep would review a conflicting PR.
pub const REFUSED_CONFLICT: &str = "the PR conflicts with its base";
/// Why the sweep would review a PR that has reported no checks.
pub const REFUSED_NO_CHECKS: &str = "no CI checks after 10 min";

/// Every "first seen in this state" key: a card waits in one state at a time.
const SEEN_KEYS: [&str; 3] = [RED_SEEN_KEY, NONE_SEEN_KEY, PENDING_SEEN_KEY];

/// The card comment for a PR whose CI stays pending.
pub fn pending_ci_comment(names: &[String]) -> String {
    format!(
        "review: waiting, CI still pending after 30 min: {} (re-run it on GitHub, or click \
Review & merge)",
        names.join(", ")
    )
}

/// The card comment for an auto review the sweep would start (`cause`) but cannot
/// (`reason`).
pub fn auto_refused_comment(cause: &str, reason: &str) -> String {
    format!("review: auto review not started ({cause}): {reason}")
}

/// The names of the checks still running or queued, each once, in GitHub's order.
fn pending_names(checks: &[Value]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for check in checks {
        if check.get("bucket").and_then(Value::as_str) != Some("pending") {
            continue;
        }
        let name = check.get("name").and_then(Value::as_str).unwrap_or("?");
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    names
}

/// How long ago the sweep first saw `head` under `key`, recording it now when it had not
/// (`None`). Every other wait of the card ends.
fn seen_for(
    tx: &Connection,
    key: &str,
    task_id: &str,
    head: &str,
    now: DateTime<Utc>,
) -> Result<Option<i64>> {
    for other in SEEN_KEYS.iter().filter(|k| **k != key) {
        command_ops::clear_firings(tx, other, task_id, None)?;
    }
    let Some(seen) = command_ops::last_fired(tx, key, task_id, head)? else {
        command_ops::clear_firings(tx, key, task_id, None)?;
        command_ops::record_firing(tx, key, task_id, head)?;
        return Ok(None);
    };
    Ok(Some(
        parse_iso(&seen).map_or(0, |t| (now - t).num_seconds()),
    ))
}

/// Comment `text` once for `head` (`said_key`); `true` when it did.
fn say_once(
    tx: &Connection,
    said_key: &str,
    task_id: &str,
    head: &str,
    text: &str,
) -> Result<bool> {
    if command_ops::last_fired(tx, said_key, task_id, head)?.is_some() {
        return Ok(false);
    }
    task_ops::comment(tx, task_id, text, REVIEW_ACTOR)?;
    command_ops::record_firing(tx, said_key, task_id, head)?;
    Ok(true)
}

impl ReviewService {
    /// The sweep read `state` for the card's PR, before anything else uses it: CI that reads
    /// anything but red (an unread one aside) ends the red wait, so the base it waited on is
    /// no longer the one to compare with. Never fails.
    pub(super) fn forget_red_base(&self, task_id: &str, state: &str) {
        if state == "failure" || state == UNREAD {
            return;
        }
        let cleared = self
            .store
            .write(|tx| command_ops::clear_firings(tx, RED_BASE_KEY, task_id, None));
        if let Err(e) = cleared {
            tracing::warn!("CI watch of {task_id}: could not drop the red base: {e}");
        }
    }

    /// The sweep read `state` (with `checks`) for the card's PR and started no review. `true`
    /// when this started one. Never fails.
    pub(super) fn watch_pr(
        &self,
        gh: &Gh,
        task_id: &str,
        url: &str,
        state: &str,
        checks: &[Value],
        now: DateTime<Utc>,
    ) -> bool {
        match self.try_watch_pr(gh, task_id, url, state, checks, now) {
            Ok(started) => started,
            Err(e) => {
                tracing::warn!("CI watch of {task_id} failed: {e}");
                false
            }
        }
    }

    fn try_watch_pr(
        &self,
        gh: &Gh,
        task_id: &str,
        url: &str,
        state: &str,
        checks: &[Value],
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let key = match state {
            "failure" => RED_SEEN_KEY,
            "none" => NONE_SEEN_KEY,
            "pending" => PENDING_SEEN_KEY,
            "success" => {
                self.store.write(|tx| {
                    SEEN_KEYS
                        .iter()
                        .try_for_each(|k| command_ops::clear_firings(tx, k, task_id, None))
                })?;
                return Ok(false);
            }
            // GitHub could not be read: wait for a real answer.
            _ => return Ok(false),
        };
        let head = match gh.pr_head(url) {
            Ok(Some(h)) => h,
            Ok(None) => return Ok(false),
            Err(e) => {
                tracing::warn!("CI watch: no head for {url}: {e}");
                return Ok(false);
            }
        };
        let sha = head.oid.as_str();
        if head.mergeable == "CONFLICTING" {
            tracing::info!("review: {task_id}: PR conflicts with its base, auto review");
            return self.start_or_say(task_id, url, sha, REFUSED_CONFLICT);
        }
        let (waited, said, red) = self.store.write(|tx| {
            let Some(age) = seen_for(tx, key, task_id, sha, now)? else {
                return Ok((false, false, false));
            };
            let said = match state {
                "failure" if age >= RED_WAIT_SECS => {
                    let text = red_ci_comment(&failing_names(checks));
                    say_once(tx, RED_SAID_KEY, task_id, sha, &text)?
                }
                "pending" if age >= PENDING_WAIT_SECS => {
                    let text = pending_ci_comment(&pending_names(checks));
                    say_once(tx, PENDING_SAID_KEY, task_id, sha, &text)?
                }
                _ => false,
            };
            let red = state == "failure" && age >= RED_WAIT_SECS;
            Ok((state == "none" && age >= NONE_WAIT_SECS, said, red))
        })?;
        if said {
            tracing::info!("review: {task_id}: CI {state} on {sha}, waiting comment posted");
        }
        if red {
            self.recheck_red_base(gh, task_id, url, &head.base)?;
        }
        if waited {
            tracing::info!("review: {task_id}: no checks on {sha}, auto review");
            return self.start_or_say(task_id, url, sha, REFUSED_NO_CHECKS);
        }
        Ok(false)
    }

    /// Start the auto review of the card's PR at head `sha` for `cause`; when it is refused,
    /// say why once for that head. `true` when a review was submitted.
    fn start_or_say(&self, task_id: &str, url: &str, sha: &str, cause: &str) -> Result<bool> {
        let reason = match self.start_auto_review(task_id, url)? {
            AutoStart::Submitted => return Ok(true),
            AutoStart::Skipped => return Ok(false),
            AutoStart::Refused(reason) => reason,
        };
        let text = auto_refused_comment(cause, &reason);
        let said = self
            .store
            .write(|tx| say_once(tx, AUTO_REFUSED_SAID_KEY, task_id, sha, &text))?;
        if said {
            tracing::info!("review: {task_id}: auto review refused on {sha}: {reason}");
        }
        Ok(false)
    }
}

#[cfg(test)]
#[path = "waiting_tests.rs"]
mod tests;
