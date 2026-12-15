//! Retrying a review that a transient failure blocked (docs/BEHAVIOR.md, A.2.8): when the
//! review runner blocked a card because claude timed out, the PR branch could not be
//! checked out (except a branch gone from the remote), CI never got a GitHub runner or a
//! GitHub network error outlasted the `gh` retries, the card goes back to Testing with a
//! new review after a growing delay. A timeout or a permanent checkout failure is retried at
//! most [`MAX_RETRIES`] times per episode (counting only the retries of such blocks); a
//! recoverable block (network error, runner outage)
//! never gives up, and says every 6 h that it is still failing. An episode ends when a
//! person or a worker moves the card to Testing.

use chrono::{DateTime, Utc};

use super::ci::NO_RUNNER_BLOCK;
use super::flow::NETWORK_BLOCK;
use super::queue::ReviewService;
use super::start::MISSING_REMOTE_REF;
use super::{Mode, REVIEW_KEY, auto::pr_url_for};
use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::provider::Provider;
use crate::domain::retry::{
    MAX_RETRIES, STILL_FAILING_SECS, retry_delay_secs, still_failing_comment,
};
use crate::domain::time::parse_iso;
use crate::domain::transient::{Class, classify, error_line};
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
const STILL_FAILING_PREFIX: &str = "↻ still failing";

/// What to do with a blocked card.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Plan {
    Skip,
    /// Post the "still failing" comment.
    GiveUp {
        reason: String,
    },
    /// Retry number `attempt` once `block_ts` is `retry_delay_secs(attempt)` old. `capped`
    /// is false for a recoverable block: there is no limit on the tries. `note` is the
    /// "still failing" comment to post first, when one is due.
    Retry {
        reason: String,
        attempt: u32,
        block_ts: String,
        capped: bool,
        note: Option<String>,
    },
}

/// The comment of the move back to Testing for retry `attempt`.
pub(super) fn retry_comment(reason: &str, attempt: u32, capped: bool) -> String {
    if capped {
        format!("{RETRY_PREFIX} ({reason}), attempt {attempt} of {MAX_RETRIES}")
    } else {
        format!("{RETRY_PREFIX} ({reason}), attempt {attempt}")
    }
}

/// A chat API whose model wrote no valid JSON three times (A.2.8, T-681): a diff that makes
/// it fail would fail on every retry, each one 3 paid calls, so the retries are capped.
const JSON_VALIDATE_FAILED: &str = "(json_validate_failed)";

/// What waiting can do for a block: a network error or a runner outage is recoverable, a
/// timeout or a checkout failure that is not a network one is not.
fn block_class(comment: &str) -> Class {
    if let Some(rest) = comment.strip_prefix(NETWORK_BLOCK) {
        match classify(rest) {
            _ if rest.ends_with(JSON_VALIDATE_FAILED) => Class::Permanent,
            f if f.class == Class::Permanent && f.kind == "unknown" => Class::Network,
            f => f.class,
        }
    } else if comment.starts_with(NO_RUNNER_BLOCK) {
        Class::ApiOutage
    } else if comment.starts_with(CHECKOUT_BLOCK_PREFIX) {
        classify(comment.trim_start_matches(BLOCK_PREFIX)).class
    } else {
        Class::Permanent
    }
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
pub(super) fn plan(rows: &[HistoryRow], now: DateTime<Utc>) -> Plan {
    let Some((block, reason)) = transient_block(rows) else {
        return Plan::Skip;
    };
    let episode_start = rows
        .iter()
        .rev()
        .find(|r| is_move(r, "testing") && r.actor != REVIEW_ACTOR)
        .map_or(0, |r| r.id);
    let class = block_class(block.comment.as_deref().unwrap_or(""));
    let capped = !class.is_recoverable();
    let (all, of_capped) = retries_done(rows, episode_start);
    let done = if capped { of_capped } else { all };
    if capped && done >= MAX_RETRIES {
        let said = rows
            .iter()
            .any(|r| r.id > block.id && r.action == "comment" && starts_with(r, GIVE_UP_PREFIX));
        return if said {
            Plan::Skip
        } else {
            Plan::GiveUp { reason }
        };
    }
    let attempt = done + 1;
    let note = (!capped)
        .then(|| still_failing_note(rows, episode_start, class, &reason, done, block, now))
        .flatten();
    Plan::Retry {
        reason,
        attempt,
        block_ts: block.ts.clone(),
        capped,
        note,
    }
}

/// The retries of the episode (oldest first): all of them, and those of a capped block (the
/// block each one retried, the latest before it, is not recoverable). Only the latter count
/// toward [`MAX_RETRIES`], so uncapped network retries do not use up the cap of a later
/// capped block (T-698).
fn retries_done(rows: &[HistoryRow], episode_start: i64) -> (u32, u32) {
    let (mut all, mut of_capped, mut capped_block) = (0, 0, false);
    for r in rows.iter().filter(|r| r.id > episode_start) {
        if is_move(r, "blocked") {
            capped_block = !block_class(r.comment.as_deref().unwrap_or("")).is_recoverable();
        } else if r.actor == REVIEW_ACTOR
            && is_move(r, "testing")
            && r.from_status.as_deref() == Some("blocked")
            && starts_with(r, RETRY_PREFIX)
        {
            all += 1;
            of_capped += u32::from(capped_block);
        }
    }
    (all, of_capped)
}

/// The "still failing" comment of an uncapped episode: after a retry, when its first block
/// is six hours old and no note was posted in the last six hours.
fn still_failing_note(
    rows: &[HistoryRow],
    episode_start: i64,
    class: Class,
    reason: &str,
    done: u32,
    block: &HistoryRow,
    now: DateTime<Utc>,
) -> Option<String> {
    let first = rows
        .iter()
        .find(|r| r.id > episode_start && r.actor == REVIEW_ACTOR && is_move(r, "blocked"))?;
    let since = parse_iso(&first.ts)?;
    if done < 1 || (now - since).num_seconds() < STILL_FAILING_SECS {
        return None;
    }
    let said_lately = rows.iter().any(|r| {
        r.actor == REVIEW_ACTOR
            && r.id > episode_start
            && starts_with(r, STILL_FAILING_PREFIX)
            && parse_iso(&r.ts).is_some_and(|t| (now - t).num_seconds() < STILL_FAILING_SECS)
    });
    if said_lately {
        return None;
    }
    let block_at = parse_iso(&block.ts)?;
    let next_at = block_at + chrono::TimeDelta::seconds(retry_delay_secs(done + 1));
    Some(still_failing_comment(
        class,
        &error_line(reason),
        done,
        since,
        next_at,
    ))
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
        match plan(&rows, now) {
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
                capped,
                note,
            } => {
                if let Some(note) = note {
                    self.store
                        .write(|tx| task_ops::comment(tx, id, &note, REVIEW_ACTOR))?;
                }
                let due = parse_iso(&block_ts)
                    .is_some_and(|t| (now - t).num_seconds() >= retry_delay_secs(attempt));
                if !due {
                    return Ok(false);
                }
                self.retry_review(id, &retry_comment(&reason, attempt, capped))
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
        if task.archived_at.is_some()
            || pr_url_for(&task).is_none()
            || self.account(&task.project_id).is_none()
        {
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
    /// chosen for the run that failed; for Auto-merge an `auto` review whose firing is
    /// recorded first, so the automatic trigger does not start a second review for this stay.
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
        if auto {
            self.submit_auto(&task, reviewer)?;
        } else {
            self.submit_with_reviewer(
                &task.id,
                &task.project_id,
                &task.title,
                Mode::Button,
                false,
                reviewer,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "retry_reviewer_tests.rs"]
mod reviewer_tests;
#[cfg(test)]
#[path = "retry_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "retry_uncapped_tests.rs"]
mod uncapped_tests;
