//! A Testing card of an Auto-merge project whose PR CI stays red (docs/BEHAVIOR.md, A.2.1).
//! The auto review waits for green and the CI fix round only runs inside a review, so such a
//! card would sit in Testing without a word. Once its PR head has read red for
//! [`RED_WAIT_SECS`], the GitHub sweep says why on the card, once per head.

use chrono::{DateTime, Utc};
use serde_json::Value;

use super::queue::ReviewService;
use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::ci::failing;
use crate::domain::time::parse_iso;
use crate::ext::gh::Gh;
use crate::store::{Result, command_ops, task_ops};

/// `rule_firings` key: when the sweep first saw the PR head (the anchor) red.
pub const RED_SEEN_KEY: &str = "builtin:review-ci-red";
/// `rule_firings` key: the PR heads (the anchor) the waiting comment was posted for.
pub const RED_SAID_KEY: &str = "builtin:review-ci-red-comment";
/// How long a head stays red before the card says so.
pub const RED_WAIT_SECS: i64 = 600;

/// The card comment for a PR whose CI stays red.
pub fn red_ci_comment(names: &[String]) -> String {
    format!(
        "review: waiting, CI is failing: {} (push a fix, or click Review & merge to let the \
review try one)",
        names.join(", ")
    )
}

/// The names of the failing checks, each once, in GitHub's order.
fn failing_names(checks: &[Value]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for check in failing(checks) {
        let name = check.get("name").and_then(Value::as_str).unwrap_or("?");
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    names
}

impl ReviewService {
    /// The sweep read `state` (with `checks`) for the card's PR and started no review: a
    /// `failure` starts or continues the wait on the PR head, and comments once it has
    /// lasted [`RED_WAIT_SECS`]; `pending` or `success` ends the wait. `true` when it
    /// commented. Never fails.
    pub(super) fn watch_red_ci(
        &self,
        gh: &Gh,
        task_id: &str,
        url: &str,
        state: &str,
        checks: &[Value],
        now: DateTime<Utc>,
    ) -> bool {
        match self.try_watch_red_ci(gh, task_id, url, state, checks, now) {
            Ok(said) => said,
            Err(e) => {
                tracing::warn!("red CI watch of {task_id} failed: {e}");
                false
            }
        }
    }

    fn try_watch_red_ci(
        &self,
        gh: &Gh,
        task_id: &str,
        url: &str,
        state: &str,
        checks: &[Value],
        now: DateTime<Utc>,
    ) -> Result<bool> {
        match state {
            "failure" => {}
            "pending" | "success" => {
                self.store
                    .write(|tx| command_ops::clear_firings(tx, RED_SEEN_KEY, task_id, None))?;
                return Ok(false);
            }
            // `none`: no checks, or GitHub could not be read; wait for a real answer.
            _ => return Ok(false),
        }
        let head = match gh.pr_head_oid(url) {
            Ok(Some(h)) if !h.is_empty() => h,
            Ok(_) => return Ok(false),
            Err(e) => {
                tracing::warn!("red CI watch: no head for {url}: {e}");
                return Ok(false);
            }
        };
        let names = failing_names(checks);
        let said = self.store.write(|tx| {
            if command_ops::last_fired(tx, RED_SAID_KEY, task_id, &head)?.is_some() {
                return Ok(false);
            }
            let Some(seen) = command_ops::last_fired(tx, RED_SEEN_KEY, task_id, &head)? else {
                // A new head (a push) or a red after a re-run: the wait starts now.
                command_ops::clear_firings(tx, RED_SEEN_KEY, task_id, None)?;
                command_ops::record_firing(tx, RED_SEEN_KEY, task_id, &head)?;
                return Ok(false);
            };
            let red_for = parse_iso(&seen).map_or(0, |t| (now - t).num_seconds());
            if red_for < RED_WAIT_SECS {
                return Ok(false);
            }
            task_ops::comment(tx, task_id, &red_ci_comment(&names), REVIEW_ACTOR)?;
            command_ops::record_firing(tx, RED_SAID_KEY, task_id, &head)?;
            Ok(true)
        })?;
        if said {
            tracing::info!("review: {task_id}: CI red on {head}, waiting comment posted");
        }
        Ok(said)
    }
}

#[cfg(test)]
#[path = "red_ci_tests.rs"]
mod tests;
