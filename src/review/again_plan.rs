//! What the sweep of ended runs does with one of them (docs/BEHAVIOR.md, A.2.8, T-573): the
//! planner behind [`ReviewService::try_again_ended_runs_at`](super).

use rusqlite::Connection;

use super::EXIT_RETRY_LATER;
use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::time::parse_iso;
use crate::domain::transient::{Class, classify};
use crate::store::history;

use super::{AGAIN_HEAD_KEY, AGAIN_KEY, AGAIN_MAX, pr_url_for};
use crate::review::REVIEW_KEY;
use crate::review::queue::ReviewService;
use crate::store::command_ops;
use crate::store::{Result, projects, tasks};

/// The newest comment by `agent:review` of the stay `stay` (the card's history after its
/// `moved_at`), the text the end of the run is classified from.
pub(super) fn last_review_comment(c: &Connection, id: &str, stay: &str) -> Result<Option<String>> {
    let since = parse_iso(stay);
    Ok(history::for_task(c, id, None)?
        .into_iter()
        .rev()
        .filter(|r| r.actor == REVIEW_ACTOR && r.action == "comment")
        .find(|r| match (since, parse_iso(&r.ts)) {
            (Some(s), Some(t)) => t >= s,
            _ => true,
        })
        .and_then(|r| r.comment))
}

/// The class of an ended run, from the tail of its [`AGAIN_DUE_KEY`] anchor (Decision 4):
/// exit 75 is recoverable, a usage limit when the newest review comment of the stay says so,
/// else an API outage; any other exit code and a spawn failure are permanent (capped).
pub fn again_class(c: &Connection, id: &str, stay: &str, tail: &str) -> Result<Class> {
    if tail.parse::<i32>() != Ok(EXIT_RETRY_LATER) {
        return Ok(Class::Permanent);
    }
    let class = last_review_comment(c, id, stay)?.map(|t| classify(&t).class);
    Ok(match class {
        Some(limit @ Class::UsageLimit { .. }) => limit,
        _ => Class::ApiOutage,
    })
}

/// The first retry of the stay `stay` not done yet, `None` when they are spent.
///
/// A `capped` (permanent) run has [`AGAIN_MAX`] of them; a recoverable one has no upper bound.
pub(super) fn next_retry(
    c: &Connection,
    id: &str,
    stay: &str,
    capped: bool,
) -> Result<Option<u32>> {
    let last = if capped { AGAIN_MAX } else { u32::MAX };
    for k in 1..=last {
        if command_ops::last_fired(c, AGAIN_KEY, id, &format!("{stay}#{k}"))?.is_none() {
            return Ok(Some(k));
        }
    }
    Ok(None)
}

/// What the sweep does with one ended run.
pub(super) enum Step {
    Drop(&'static str),
    Wait,
    GiveUp(String),
    /// Read the PR head (`url`); `known` is the head recorded after the run, if any.
    Head {
        url: String,
        known: Option<String>,
        k: u32,
        due: bool,
    },
}

impl ReviewService {
    /// Read what to do with the run of card `id` in stay `stay`; `capped` is
    /// whether its retries are limited, `is_due(k)` whether retry `k` is due.
    pub(super) fn plan_again(
        &self,
        c: &Connection,
        id: &str,
        stay: &str,
        capped: bool,
        is_due: impl Fn(u32) -> bool,
    ) -> Result<Step> {
        let Some(task) = tasks::get(c, &self.att_dir, id, Some(0))? else {
            return Ok(Step::Drop("the card is gone"));
        };
        if task.status != "testing" || task.archived_at.is_some() || task.moved_at != stay {
            return Ok(Step::Drop("the card left Testing"));
        }
        if !projects::get(c, &task.project_id)?.is_some_and(|p| p.auto_merge) {
            return Ok(Step::Drop("Auto-merge is off"));
        }
        let Some(url) = pr_url_for(&task) else {
            return Ok(Step::Drop("the card has no PR"));
        };
        if self.account_of(c, &task.project_id).is_none() {
            return Ok(Step::Drop("no GitHub user"));
        }
        if command_ops::get_job(c, REVIEW_KEY, id)?.is_some() {
            return Ok(Step::Wait);
        }
        let Some(k) = next_retry(c, id, stay, capped)? else {
            return Ok(Step::GiveUp(stay.to_string()));
        };
        let known = command_ops::firings(c, AGAIN_HEAD_KEY, Some(id))?
            .into_iter()
            .next()
            .map(|(_, head, _)| head);
        Ok(Step::Head {
            url,
            known,
            k,
            due: is_due(k),
        })
    }
}
