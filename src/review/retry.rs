//! Retrying a review that a transient failure blocked (docs/BEHAVIOR.md, A.2.8): when the
//! review runner blocked a card because claude timed out, the PR branch could not be
//! checked out (except a branch gone from the remote), CI never got a GitHub runner or a
//! GitHub network error outlasted the `gh` retries, the card goes back to Testing with a
//! new review after a growing delay, at most [`MAX_RETRIES`] times per episode. An episode
//! ends when a person or a worker moves the card to Testing.

use chrono::{DateTime, Utc};

use super::ci::NO_RUNNER_BLOCK;
use super::flow::NETWORK_BLOCK;
use super::queue::ReviewService;
use super::start::MISSING_REMOTE_REF;
use super::{AUTO_KEY, Mode, REVIEW_KEY, auto::pr_url_for};
use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::provider::Provider;
use crate::domain::retry::{MAX_RETRIES, retry_delay_secs};
use crate::domain::time::parse_iso;
use crate::store::history::{self, HistoryRow};
use crate::store::tasks::{ListQuery, Task};
use crate::store::{Result, StoreError, command_ops, projects, settings, task_ops, tasks};

const BLOCK_PREFIX: &str = "review: ";
/// `review: <provider id> timed out`, for any provider (claude's is the original).
fn is_timeout_block(comment: &str) -> bool {
    Provider::ALL
        .iter()
        .any(|p| comment == format!("review: {} timed out", p.as_str()))
}
const CHECKOUT_BLOCK_PREFIX: &str = "review: could not check out the PR branch";
const RETRY_PREFIX: &str = "review: retrying after a transient failure";
const GIVE_UP_PREFIX: &str = "review: still failing after automatic retries";

/// What to do with a blocked card.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Plan {
    Skip,
    /// Post the "still failing" comment.
    GiveUp {
        reason: String,
    },
    /// Retry number `attempt` once `block_ts` is `retry_delay_secs(attempt)` old.
    Retry {
        reason: String,
        attempt: u32,
        block_ts: String,
    },
}

/// The comment of the move back to Testing for retry `attempt`.
pub(super) fn retry_comment(reason: &str, attempt: u32) -> String {
    format!("{RETRY_PREFIX} ({reason}), attempt {attempt} of {MAX_RETRIES}")
}

fn is_move(r: &HistoryRow, to: &str) -> bool {
    r.action == "move" && r.to_status.as_deref() == Some(to)
}

fn starts_with(r: &HistoryRow, prefix: &str) -> bool {
    r.comment.as_deref().is_some_and(|c| c.starts_with(prefix))
}

/// The card's latest move into Blocked, when the review made it for a transient failure,
/// with the reason (the comment without `review: `).
pub(super) fn transient_block(rows: &[HistoryRow]) -> Option<(&HistoryRow, String)> {
    let block = rows.iter().rev().find(|r| is_move(r, "blocked"))?;
    let comment = block.comment.as_deref().unwrap_or("");
    let transient = is_timeout_block(comment)
        || (comment.starts_with(CHECKOUT_BLOCK_PREFIX) && !comment.contains(MISSING_REMOTE_REF))
        || comment.starts_with(NO_RUNNER_BLOCK)
        || comment.starts_with(NETWORK_BLOCK);
    if block.actor != REVIEW_ACTOR || !transient {
        return None;
    }
    Some((block, comment.trim_start_matches(BLOCK_PREFIX).to_string()))
}

/// Read the episode of a blocked card from its history (oldest first).
pub(super) fn plan(rows: &[HistoryRow]) -> Plan {
    let Some((block, reason)) = transient_block(rows) else {
        return Plan::Skip;
    };
    let episode_start = rows
        .iter()
        .rev()
        .find(|r| is_move(r, "testing") && r.actor != REVIEW_ACTOR)
        .map_or(0, |r| r.id);
    let done = rows
        .iter()
        .filter(|r| {
            r.id > episode_start
                && r.actor == REVIEW_ACTOR
                && is_move(r, "testing")
                && r.from_status.as_deref() == Some("blocked")
                && starts_with(r, RETRY_PREFIX)
        })
        .count() as u32;
    if done >= MAX_RETRIES {
        let said = rows
            .iter()
            .any(|r| r.id > block.id && r.action == "comment" && starts_with(r, GIVE_UP_PREFIX));
        return if said {
            Plan::Skip
        } else {
            Plan::GiveUp { reason }
        };
    }
    Plan::Retry {
        reason,
        attempt: done + 1,
        block_ts: block.ts.clone(),
    }
}

impl ReviewService {
    /// Move the cards whose review was blocked by a transient failure back to Testing and
    /// start a new review, when the delay of the attempt has passed; the ids moved. Never
    /// fails.
    pub fn retry_transient_blocks(&self) -> Vec<String> {
        self.retry_transient_blocks_at(Utc::now())
    }

    pub(super) fn retry_transient_blocks_at(&self, now: DateTime<Utc>) -> Vec<String> {
        let blocked = self.store.read(|c| {
            if settings::current(c)?.automation_paused {
                return Ok(Vec::new());
            }
            let q = ListQuery {
                status: Some("blocked"),
                ..ListQuery::default()
            };
            tasks::list(c, &self.att_dir, &q)
        });
        let blocked = match blocked {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!("review retry: could not list the blocked cards: {e}");
                return Vec::new();
            }
        };
        let mut moved = Vec::new();
        for card in blocked {
            match self.retry_one(&card.id, now) {
                Ok(true) => {
                    tracing::info!(
                        "review retry: {}: back to Testing, review submitted",
                        card.id
                    );
                    moved.push(card.id)
                }
                Ok(false) => {}
                Err(e) => tracing::warn!("review retry of {} failed: {e}", card.id),
            }
        }
        moved
    }

    /// `true` when the card was moved back to Testing.
    fn retry_one(&self, id: &str, now: DateTime<Utc>) -> Result<bool> {
        let rows = self.store.read(|c| history::for_task(c, id, None))?;
        match plan(&rows) {
            Plan::Skip => Ok(false),
            Plan::GiveUp { reason } => {
                let text = format!(
                    "{GIVE_UP_PREFIX} ({reason}, {MAX_RETRIES} retries): move the card to \
Testing and click Review & merge to try again"
                );
                self.store
                    .write(|tx| task_ops::comment(tx, id, &text, REVIEW_ACTOR))?;
                Ok(false)
            }
            Plan::Retry {
                reason,
                attempt,
                block_ts,
            } => {
                let due = parse_iso(&block_ts)
                    .is_some_and(|t| (now - t).num_seconds() >= retry_delay_secs(attempt));
                if !due {
                    return Ok(false);
                }
                self.retry_review(id, &retry_comment(&reason, attempt))
            }
        }
    }

    /// Move the card `blocked -> testing` with `comment`, reset its run budget and submit
    /// its review; `false` when it has no PR, there is no GitHub user, or it left Blocked.
    pub(super) fn retry_review(&self, id: &str, comment: &str) -> Result<bool> {
        let Some(task) = self
            .store
            .read(|c| tasks::get(c, &self.att_dir, id, Some(0)))?
        else {
            return Ok(false);
        };
        if task.archived_at.is_some() || pr_url_for(&task).is_none() || self.cfg.gh_user.is_none() {
            return Ok(false);
        }
        let moved = self.store.write(|tx| {
            match task_ops::move_to(
                tx,
                id,
                "testing",
                REVIEW_ACTOR,
                Some(comment),
                None,
                Some("blocked"),
            ) {
                Err(StoreError::Conflict(_)) => return Ok(None),
                other => other?,
            }
            // The run that failed was started with this reviewer: the retry keeps it.
            let reviewer = command_ops::last_reviewer(tx, REVIEW_KEY, id)?;
            command_ops::reset_runs(tx, REVIEW_KEY, id)?;
            Ok(Some(reviewer.as_deref().and_then(Provider::parse)))
        })?;
        let Some(reviewer) = moved else {
            return Ok(false);
        };
        self.start_retried_review(id, reviewer)?;
        Ok(true)
    }

    /// Submit the review of a card just moved back to Testing, with `reviewer` when one was
    /// chosen for the run that failed; for Auto-merge also record the firing, so the
    /// automatic trigger does not start a second review for this stay.
    fn start_retried_review(&self, id: &str, reviewer: Option<Provider>) -> Result<()> {
        let Some(task): Option<Task> = self
            .store
            .read(|c| tasks::get(c, &self.att_dir, id, Some(0)))?
        else {
            return Ok(());
        };
        let auto = self
            .store
            .read(|c| projects::get(c, &task.project_id))?
            .is_some_and(|p| p.auto_merge);
        let mode = if auto { Mode::Auto } else { Mode::Button };
        self.submit_with_reviewer(
            &task.id,
            &task.project_id,
            &task.title,
            mode,
            false,
            reviewer,
        )?;
        if auto {
            self.store
                .write(|tx| command_ops::record_firing(tx, AUTO_KEY, id, &task.moved_at))?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "retry_tests.rs"]
mod tests;
