//! What the sweep of ended runs does with one of them (docs/BEHAVIOR.md, A.2.8, T-573): the
//! planner behind [`ReviewService::try_again_ended_runs_at`](super).

use rusqlite::Connection;

use super::{AGAIN_HEAD_KEY, AGAIN_KEY, AGAIN_MAX, again_delay_secs, pr_url_for};
use crate::review::REVIEW_KEY;
use crate::review::queue::ReviewService;
use crate::store::command_ops;
use crate::store::{Result, projects, tasks};

/// The first retry of the stay `stay` not done yet, `None` when they are spent.
pub(super) fn next_retry(c: &Connection, id: &str, stay: &str) -> Result<Option<u32>> {
    for k in 1..=AGAIN_MAX {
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
    /// Read what to do with the run of card `id` that ended `waited` s ago in stay `stay`.
    pub(super) fn plan_again(
        &self,
        c: &Connection,
        id: &str,
        stay: &str,
        waited: i64,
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
        if self.cfg.gh_user.is_none() {
            return Ok(Step::Drop("no GitHub user"));
        }
        if command_ops::get_job(c, REVIEW_KEY, id)?.is_some() {
            return Ok(Step::Wait);
        }
        let Some(k) = next_retry(c, id, stay)? else {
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
            due: waited >= again_delay_secs(k),
        })
    }
}
