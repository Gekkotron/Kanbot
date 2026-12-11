//! A Testing card of an Auto-merge project whose PR CI stays red (docs/BEHAVIOR.md, A.2.1).
//! The auto review waits for green and the CI fix round only runs inside a review, so such a
//! card would sit in Testing without a word. Once its PR head has read red for
//! [`RED_WAIT_SECS`], the GitHub sweep says why on the card, once per head
//! ([`super::waiting`] keeps the wait).
//!
//! A red PR may be fixed by its base: a push to `main` that fixes a check. While the card
//! waits on red CI, each new commit of the base branch is merged into the PR branch once
//! (`gh pr update-branch`, T-573), so CI runs on the new base; a green head then starts the
//! auto review as usual. Re-running the old checks would test the old base again.

use rusqlite::{Connection, params};
use serde_json::Value;

use super::queue::ReviewService;
use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::ci::failing;
use crate::ext::gh::Gh;
use crate::store::{Result, command_ops, task_ops};

/// `rule_firings` key: when the sweep first saw the PR head (the anchor) red.
pub const RED_SEEN_KEY: &str = "builtin:review-ci-red";
/// `rule_firings` key: the PR heads (the anchor) the waiting comment was posted for.
pub const RED_SAID_KEY: &str = "builtin:review-ci-red-comment";
/// How long a head stays red before the card says so.
pub const RED_WAIT_SECS: i64 = 600;
/// `rule_firings` key: the base-branch commits (the anchor) seen while the card waited on
/// red CI. Cleared when its CI reads anything but red, when the card starts a new stay in
/// Testing, and by each GitHub sweep once the card is out of Testing or archived.
pub const RED_BASE_KEY: &str = "builtin:review-ci-red-base";

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// The card comment once the base branch `base`, moved to `sha`, was merged into the PR.
pub fn red_base_updated_comment(base: &str, sha: &str) -> String {
    format!(
        "review: CI is failing and {base} moved to {}: merged it into the PR branch, so CI runs \
again on the new base",
        short(sha)
    )
}

/// The card comment when that merge failed.
pub fn red_base_failed_comment(base: &str, sha: &str, err: &str) -> String {
    format!(
        "review: CI is failing and {base} moved to {}, but the PR branch could not be \
updated: {err}",
        short(sha)
    )
}

/// The card comment for a PR whose CI stays red.
pub fn red_ci_comment(names: &[String]) -> String {
    format!(
        "review: waiting, CI is failing: {} (push a fix, or click Review & merge to let the \
review try one)",
        names.join(", ")
    )
}

/// The names of the failing checks, each once, in GitHub's order.
pub(super) fn failing_names(checks: &[Value]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for check in failing(checks) {
        let name = check.get("name").and_then(Value::as_str).unwrap_or("?");
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    names
}

/// Drop the card's red-base rows recorded before its current stay in Testing began: a card
/// that left Testing red and came back red compares with the base it sees now.
fn forget_earlier_stays(tx: &Connection, task_id: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM rule_firings WHERE rule_key=?1 AND task_id=?2 \
         AND fired_at < (SELECT moved_at FROM tasks WHERE id=?2)",
        params![RED_BASE_KEY, task_id],
    )?;
    Ok(())
}

/// Drop the red-base rows of every card no longer waiting in Testing: gone, archived, or
/// in another column (done, back to work).
pub(super) fn prune_red_bases(tx: &Connection) -> Result<()> {
    tx.execute(
        "DELETE FROM rule_firings WHERE rule_key=?1 AND task_id NOT IN \
         (SELECT id FROM tasks WHERE status='testing' AND archived_at IS NULL)",
        params![RED_BASE_KEY],
    )?;
    Ok(())
}

impl ReviewService {
    /// The card has waited on red CI for its PR `url`, whose base branch is `base`: when
    /// that branch moved since the wait began, merge it into the PR once for that commit
    /// and say so. A `gh` failure to read the branch waits for the next sweep.
    pub(super) fn recheck_red_base(
        &self,
        gh: &Gh,
        task_id: &str,
        url: &str,
        base: &str,
    ) -> Result<()> {
        if base.is_empty() {
            return Ok(());
        }
        let sha = match gh.branch_sha(url, base) {
            Ok(Some(sha)) => sha,
            Ok(None) => return Ok(()),
            Err(e) => {
                tracing::warn!("CI watch: no {base} commit for {url}: {e}");
                return Ok(());
            }
        };
        let moved = self.store.write(|tx| {
            forget_earlier_stays(tx, task_id)?;
            let seen = command_ops::firings(tx, RED_BASE_KEY, Some(task_id))?;
            if seen.iter().any(|(_, anchor, _)| *anchor == sha) {
                return Ok(false);
            }
            command_ops::record_firing(tx, RED_BASE_KEY, task_id, &sha)?;
            Ok(!seen.is_empty())
        })?;
        if !moved {
            return Ok(());
        }
        let text = match gh.update_branch(url) {
            Ok(()) => {
                tracing::info!("review: {task_id}: CI red, {base} moved, PR branch updated");
                red_base_updated_comment(base, &sha)
            }
            Err(e) => {
                tracing::warn!("review: {task_id}: could not update the PR branch: {e}");
                red_base_failed_comment(base, &sha, &e)
            }
        };
        self.store
            .write(|tx| task_ops::comment(tx, task_id, &text, REVIEW_ACTOR))
    }
}

#[cfg(test)]
#[path = "red_ci_tests.rs"]
mod tests;
