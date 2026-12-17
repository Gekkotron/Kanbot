//! Trying an auto review again after a run that ended "try again later" (exit 75) or
//! crashed with the card still in Testing (docs/BEHAVIOR.md, A.2.8, T-573). The A.2.8 retry
//! of transient blocks only looks at Blocked cards, so without this such a card would sit in
//! Testing with no review and nothing scheduled.
//!
//! The end of the run is a `rule_firings` row ([`AGAIN_DUE_KEY`], anchor = the card's
//! `moved_at` and the exit code) written when the job finishes; the 60 s sweep turns it into
//! a new `auto` review once retry k's delay has passed. A run that ended 75 is recoverable
//! and retried with no cap on the shared back-off, after the usage reset on a usage limit
//! (T-592); a crash or a spawn failure is retried at most [`AGAIN_MAX`] times per stay
//! in Testing, counted apart from the uncapped retries. It drops the row when the card left
//! Testing, its project left Auto-merge, its PR is gone or its PR head moved since the run
//! ended. A retry whose process cannot be spawned uses its slot without a comment and is due
//! again after the next delay, so a spawn that keeps failing ends in the give-up comment too
//! (T-577), unless the stay has an uncapped retry: its spawn failures stay uncapped. So is a
//! queued `auto` review whose process the queue could not spawn when it came to start it
//! (T-579).

use chrono::{DateTime, Utc};
use rusqlite::Connection;

use self::plan::{Step, slot_anchor};
use super::auto::pr_url_for;
use super::flow::EXIT_RETRY_LATER;
use super::queue::{ReviewService, Submitted};
use super::{Mode, REVIEW_KEY};
use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::provider::Provider;
use crate::domain::retry::next_try_at;
use crate::domain::time::{format_iso, parse_iso};
use crate::domain::transient::Class;
use crate::store::command_ops::{self, JobRow};
use crate::store::{Result, settings, task_ops, tasks};

/// `rule_firings` key: a run that ended to be tried again (anchor `<moved_at>|<exit code>`,
/// fired_at = when it ended). At most one per card.
pub const AGAIN_DUE_KEY: &str = "builtin:review-again-due";
/// `rule_firings` key: the PR head the sweep first read after that run (the anchor).
pub const AGAIN_HEAD_KEY: &str = "builtin:review-again-head";
/// `rule_firings` key: retry k of a stay in Testing (anchor `<moved_at>#<k>` when capped,
/// `<moved_at>#u<k>` when not).
pub const AGAIN_KEY: &str = "builtin:review-again";
/// `rule_firings` key: the stays (anchor = `moved_at`) told the retries are spent.
pub const AGAIN_GAVE_UP_KEY: &str = "builtin:review-again-gave-up";
/// `rule_firings` key: the last still-failing note of a stay (anchor = `moved_at`, fired_at =
/// when it was posted) of an uncapped retry.
pub const AGAIN_NOTED_KEY: &str = "builtin:review-again-noted";
/// Automatic retries per stay in Testing.
pub const AGAIN_MAX: u32 = 3;
const FIRST_DELAY_SECS: i64 = 10 * 60;
/// The tail of an [`AGAIN_DUE_KEY`] anchor, in place of the exit code, after a retry whose
/// process could not be spawned.
const SPAWN_FAILED: &str = "spawn";

/// How long after the run ended retry `k` (1-based) waits: 10, 20, then 40 minutes.
pub fn again_delay_secs(k: u32) -> i64 {
    FIRST_DELAY_SECS << k.saturating_sub(1).min(8)
}

/// Why the run is tried again, from its exit code.
pub fn again_reason(rc: i32) -> String {
    if rc == EXIT_RETRY_LATER {
        "the run asked to try again later (exit 75)".into()
    } else {
        format!("the review run crashed (exit {rc})")
    }
}

/// Why the run is tried again, from the tail of its [`AGAIN_DUE_KEY`] anchor.
fn tail_reason(tail: &str) -> Option<String> {
    if tail == SPAWN_FAILED {
        return Some("the review process could not be started".into());
    }
    tail.parse::<i32>().ok().map(again_reason)
}

/// The comment of retry `k`; `capped` retries are counted `of 3`, the others are not.
pub fn again_comment(k: u32, capped: bool, reason: &str) -> String {
    if capped {
        format!("review: trying again ({k} of {AGAIN_MAX}) after: {reason}")
    } else {
        format!("review: trying again ({k}) after: {reason}")
    }
}

/// The comment once the retries of a stay are spent.
pub fn again_gave_up_comment(reason: &str) -> String {
    format!(
        "review: tried again {AGAIN_MAX} times, still not reviewed (last: {reason}): click \
Review & merge to try again"
    )
}

fn is_auto(job: &JobRow) -> bool {
    serde_json::from_str::<serde_json::Value>(&job.ctx)
        .ok()
        .and_then(|v| v.get("mode")?.as_str().and_then(Mode::parse))
        == Some(Mode::Auto)
}

fn forget(tx: &Connection, id: &str) -> Result<()> {
    command_ops::clear_firings(tx, AGAIN_DUE_KEY, id, None)?;
    command_ops::clear_firings(tx, AGAIN_HEAD_KEY, id, None)
}

/// The PR head rows of the card's ended run (`(anchor, fired_at)`), to put back with
/// [`due_again`].
pub(super) type Heads = Vec<(String, String)>;

fn heads(tx: &Connection, id: &str) -> Result<Heads> {
    Ok(command_ops::firings(tx, AGAIN_HEAD_KEY, Some(id))?
        .into_iter()
        .map(|(_, anchor, at)| (anchor, at))
        .collect())
}

/// Put the PR head rows `heads` of card `id` back.
fn put_heads(tx: &Connection, id: &str, heads: &Heads) -> Result<()> {
    for (anchor, at) in heads {
        command_ops::record_firing_at(tx, AGAIN_HEAD_KEY, id, anchor, at)?;
    }
    Ok(())
}

/// A review of stay `stay` could not spawn its process: the run is due again from `now`
/// (the next retry's delay), its PR head kept.
fn due_again(
    tx: &Connection,
    id: &str,
    stay: &str,
    heads: &Heads,
    now: DateTime<Utc>,
) -> Result<()> {
    forget(tx, id)?;
    put_heads(tx, id, heads)?;
    let anchor = format!("{stay}|{SPAWN_FAILED}");
    command_ops::record_firing_at(tx, AGAIN_DUE_KEY, id, &anchor, &format_iso(now))
}

/// Retry `k` of stay `stay` (`capped` or not) could not spawn its process: its slot is used,
/// not announced, and the run is due again ([`due_again`]).
fn spawn_failed(
    tx: &Connection,
    id: &str,
    stay: &str,
    (k, capped): (u32, bool),
    heads: &Heads,
    now: DateTime<Utc>,
) -> Result<()> {
    command_ops::record_firing(tx, AGAIN_KEY, id, &slot_anchor(stay, k, capped))?;
    due_again(tx, id, stay, heads, now)
}

impl ReviewService {
    /// In the transaction that finishes a job: an `auto` run that ended with exit 75 or
    /// another nonzero code while its card is still in Testing is to be tried again; any
    /// other end forgets an earlier one.
    pub(super) fn note_run_end(
        &self,
        tx: &Connection,
        task_id: &str,
        job: Option<&JobRow>,
        rc: Option<i32>,
    ) -> Result<()> {
        forget(tx, task_id)?;
        let Some(rc) = rc.filter(|c| *c != 0) else {
            return Ok(());
        };
        if !job.is_some_and(is_auto) {
            return Ok(());
        }
        let Some(task) = tasks::get(tx, &self.att_dir, task_id, Some(0))? else {
            return Ok(());
        };
        if task.status != "testing" || task.archived_at.is_some() {
            return Ok(());
        }
        let anchor = format!("{}|{rc}", task.moved_at);
        command_ops::record_firing(tx, AGAIN_DUE_KEY, task_id, &anchor)
    }

    /// Queue again the auto reviews whose run ended "try again later" or crashed, once
    /// their delay has passed; the ids queued. Nothing while automation is paused. Never
    /// fails.
    pub fn try_again_ended_runs(&self) -> Vec<String> {
        self.try_again_ended_runs_at(Utc::now())
    }

    pub(super) fn try_again_ended_runs_at(&self, now: DateTime<Utc>) -> Vec<String> {
        let due = self.store.read(|c| {
            if settings::current(c)?.automation_paused {
                return Ok(Vec::new());
            }
            command_ops::firings(c, AGAIN_DUE_KEY, None)
        });
        let due = match due {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!("review again: could not list the ended runs: {e}");
                return Vec::new();
            }
        };
        let mut queued = Vec::new();
        for (id, anchor, ended) in due {
            match self.again_one(&id, &anchor, &ended, now) {
                Ok(true) => queued.push(id),
                Ok(false) => {}
                Err(e) => tracing::warn!("review again of {id} failed: {e}"),
            }
        }
        queued
    }

    fn again_one(&self, id: &str, anchor: &str, ended: &str, now: DateTime<Utc>) -> Result<bool> {
        let Some((stay, tail, reason)) = anchor
            .rsplit_once('|')
            .and_then(|(s, tail)| Some((s.to_string(), tail, tail_reason(tail)?)))
        else {
            return self.drop_due(id, "unreadable");
        };
        let class = self.store.read(|c| again_class(c, id, &stay, tail))?;
        let capped = class == Class::Permanent;
        let ended_at = parse_iso(ended);
        // The usage limit that lifts is the one of the reviewer of the run that ended.
        let reviewer = self.store.read(|c| {
            Ok(match command_ops::last_reviewer(c, REVIEW_KEY, id)? {
                Some(r) => Provider::parse(&r),
                None => None,
            }
            .unwrap_or(settings::review_settings(c)?.reviewer))
        })?;
        // The run's comment does not carry the CLI's text, so only a reading that shows the
        // limit is the window's (a spent Gemini day) waits for its reset: a 429 or an overload
        // with quota left waits the back-off.
        let usage_reset = self.usage.limit_reset(reviewer).filter(|r| r.confirmed);
        let is_due = |k: u32| match (capped, ended_at) {
            (true, _) => ended_at.is_some_and(|t| (now - t).num_seconds() >= again_delay_secs(k)),
            (false, Some(t)) => now >= next_try_at(class, k, t, usage_reset),
            (false, None) => false,
        };
        let step = self
            .store
            .read(|c| self.plan_again(c, id, &stay, capped, is_due))?;
        let (url, known, k, due) = match step {
            Step::Drop(why) => return self.drop_due(id, why),
            Step::Wait => return Ok(false),
            Step::GiveUp(stay) => return self.give_up(id, &stay, &reason),
            Step::Head { url, known, k, due } => (url, known, k, due),
        };
        if known.is_some() && !due {
            return Ok(false);
        }
        let gh = self.gh_for_card(&self.gh(), id);
        if let Err(e) = gh.review_token() {
            tracing::warn!("review again: no gh client: {e}");
            return Ok(false);
        }
        let head = match gh.pr_head(&url) {
            Ok(Some(h)) => h.oid,
            Ok(None) => return Ok(false),
            Err(e) => {
                tracing::warn!("review again: no head for {url}: {e}");
                return Ok(false);
            }
        };
        match known {
            None => {
                self.store
                    .write(|tx| command_ops::record_firing(tx, AGAIN_HEAD_KEY, id, &head))?;
                if !due {
                    return Ok(false);
                }
            }
            Some(h) if h != head => return self.drop_due(id, "its PR head moved"),
            Some(_) => {}
        }
        if let (false, Some(ended)) = (capped, ended_at) {
            // As A.2.8: the retries run so far, and when retry k is due after this run.
            let next_at = next_try_at(class, k, ended, usage_reset);
            self.note_still_failing(id, &stay, class, k - 1, &reason, next_at, now);
        }
        self.queue_again(id, &stay, k, capped, &reason, now)
    }

    fn drop_due(&self, id: &str, why: &str) -> Result<bool> {
        tracing::info!("review again: {id}: not trying again, {why}");
        self.store.write(|tx| forget(tx, id))?;
        Ok(false)
    }

    /// The retries of stay `stay` are spent: say so once, forget the run.
    fn give_up(&self, id: &str, stay: &str, reason: &str) -> Result<bool> {
        let said = self.store.write(|tx| {
            forget(tx, id)?;
            if command_ops::last_fired(tx, AGAIN_GAVE_UP_KEY, id, stay)?.is_some() {
                return Ok(false);
            }
            command_ops::record_firing(tx, AGAIN_GAVE_UP_KEY, id, stay)?;
            task_ops::comment(tx, id, &again_gave_up_comment(reason), REVIEW_ACTOR)?;
            Ok(true)
        })?;
        if said {
            tracing::info!("review again: {id}: {AGAIN_MAX} retries spent, asking for a click");
        }
        Ok(false)
    }

    /// Retry `k` of stay `stay`: forget the run and submit an `auto` review with the
    /// reviewer of the run that ended. The retry is recorded and announced only when the
    /// review was queued or started ([`Self::announce_retry`]); when its process could not
    /// be spawned the slot is used silently and the run is due again ([`spawn_failed`]).
    fn queue_again(
        &self,
        id: &str,
        stay: &str,
        k: u32,
        capped: bool,
        reason: &str,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let claimed = self.store.write(|tx| {
            let anchor = slot_anchor(stay, k, capped);
            // Done by another sweep, or a review was queued since the plan was read.
            if command_ops::last_fired(tx, AGAIN_KEY, id, &anchor)?.is_some()
                || command_ops::get_job(tx, REVIEW_KEY, id)?.is_some()
            {
                return Ok(None);
            }
            let Some(task) = tasks::get(tx, &self.att_dir, id, Some(0))? else {
                return Ok(None);
            };
            if task.status != "testing" || task.moved_at != stay {
                return Ok(None);
            }
            let heads = heads(tx, id)?;
            forget(tx, id)?;
            let reviewer = command_ops::last_reviewer(tx, REVIEW_KEY, id)?;
            Ok(Some((
                task,
                reviewer.as_deref().and_then(Provider::parse),
                heads,
            )))
        })?;
        let Some((task, reviewer, heads)) = claimed else {
            return Ok(false);
        };
        let outcome = self.submit_with_reviewer(
            id,
            &task.project_id,
            &task.title,
            Mode::Auto,
            false,
            reviewer,
        )?;
        match outcome {
            Submitted::SpawnFailed => {
                // Nothing ran: the slot is spent. A capped retry whose spawn keeps failing ends
                // in give_up; an uncapped one keeps retrying on the back-off and never gives up.
                self.store
                    .write(|tx| spawn_failed(tx, id, stay, (k, capped), &heads, now))?;
                tracing::warn!("review again: {id}: retry {k} could not start its process");
            }
            // Kept while the retry waits, for a spawn that fails when it starts (T-579).
            Submitted::Queued => self.store.write(|tx| put_heads(tx, id, &heads))?,
            _ => {}
        }
        self.announce_retry(id, stay, k, capped, reason, outcome)
    }

    /// After the submit of retry `k`: a review queued or started records the retry and
    /// says so on the card; `true` then. Any other outcome (a job queued meanwhile, a run
    /// budget spent and the card Blocked, a process that could not be spawned) leaves no
    /// trace of the retry.
    pub(super) fn announce_retry(
        &self,
        id: &str,
        stay: &str,
        k: u32,
        capped: bool,
        reason: &str,
        outcome: Submitted,
    ) -> Result<bool> {
        if !matches!(outcome, Submitted::Started | Submitted::Queued) {
            tracing::info!("review again: {id}: retry {k} not submitted ({outcome:?})");
            return Ok(false);
        }
        self.store.write(|tx| {
            command_ops::record_firing(tx, AGAIN_KEY, id, &slot_anchor(stay, k, capped))?;
            task_ops::comment(tx, id, &again_comment(k, capped, reason), REVIEW_ACTOR)
        })?;
        tracing::info!("review again: {id}: retry {k} after: {reason}");
        Ok(true)
    }
}

#[path = "again_note.rs"]
mod note;
#[path = "again_plan.rs"]
mod plan;
pub use self::plan::again_class;
#[path = "again_queued.rs"]
mod queued;

#[cfg(test)]
#[path = "again_gemini_tests.rs"]
mod gemini_tests;
#[cfg(test)]
#[path = "again_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "again_uncapped_tests.rs"]
mod uncapped_tests;
