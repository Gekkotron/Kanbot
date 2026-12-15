//! Rechecking the blocked cards of a project when a person asks (docs/BEHAVIOR.md, A.2.9):
//! a card whose PR is already merged goes to Done, a review blocked by a transient failure is
//! retried now instead of after its delay, and every other card stays blocked with what to do.

use serde::Serialize;

use super::auto::pr_url_for;
use super::queue::ReviewService;
use super::retry::{Plan, plan, retry_comment, transient_block};
use crate::domain::retry::MAX_RETRIES;
use crate::ext::gh::Gh;
use crate::store::history::{self, HistoryRow};
use crate::store::tasks::{ListQuery, Task};
use crate::store::{Result, StoreError, projects, settings, task_ops, tasks};

/// What the recheck did with one blocked card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rechecked {
    pub id: String,
    pub title: String,
    /// `done` (its PR is merged), `retried` (its review started again) or `left`.
    pub action: &'static str,
    /// The comment of the card's latest move into Blocked.
    pub reason: Option<String>,
    /// What the recheck found, or what a person can do.
    pub note: String,
}

const NO_GH_USER: &str = "no KANBAN_GH_USER";

/// A comment of the move into Blocked made when the review ran out of runs.
const MAX_RUNS_BLOCK: &str = "'review' already ran ";

/// What a PR on GitHub says about a blocked card.
enum PrSays {
    Merged(String),
    Closed,
    /// Open, no PR, or no answer (with why, when it could not be read).
    Nothing(Option<String>),
}

impl ReviewService {
    /// Recheck every blocked, unarchived card of `project_id`; `actor` makes the moves to
    /// Done. Blocking: runs `gh`. Fails only when the project does not exist or the store
    /// fails.
    pub fn recheck_blocked(&self, project_id: &str, actor: &str) -> Result<Vec<Rechecked>> {
        let (cards, paused) = self.store.read(|c| {
            projects::get_required(c, project_id)?;
            let q = ListQuery {
                status: Some("blocked"),
                project_id: Some(project_id),
                ..ListQuery::default()
            };
            Ok((
                tasks::list(c, &self.att_dir, &q)?,
                settings::current(c)?.automation_paused,
            ))
        })?;
        // Every card here is of `project_id`: they read as its account.
        let gh = Gh::new(
            &*self.cmd,
            self.cfg.path_appended(),
            self.account(project_id),
        );
        let mut out = Vec::new();
        for listed in cards {
            // The list carries no agent status (where a worker's PR URL lives); the card does.
            let Some(task) = self
                .store
                .read(|c| tasks::get(c, &self.att_dir, &listed.id, Some(0)))?
            else {
                continue;
            };
            out.push(self.recheck_one(&gh, &task, actor, paused)?);
        }
        Ok(out)
    }

    fn recheck_one(&self, gh: &Gh, task: &Task, actor: &str, paused: bool) -> Result<Rechecked> {
        let rows = self.store.read(|c| history::for_task(c, &task.id, None))?;
        let reason = rows
            .iter()
            .rev()
            .find(|r| r.action == "move" && r.to_status.as_deref() == Some("blocked"))
            .and_then(|r| r.comment.clone());
        let item = |action, note: String| Rechecked {
            id: task.id.clone(),
            title: task.title.clone(),
            action,
            reason: reason.clone(),
            note,
        };
        let pr_note = match self.pr_says(gh, task) {
            PrSays::Merged(url) => {
                return Ok(if self.finish_merged(&task.id, &url, actor)? {
                    item("done", format!("PR {url} is merged: moved to Done"))
                } else {
                    item("left", "the card left Blocked meanwhile".into())
                });
            }
            PrSays::Closed => {
                return Ok(item(
                    "left",
                    "its PR was closed without merging: reopen it, or move the card yourself"
                        .into(),
                ));
            }
            PrSays::Nothing(note) => note,
        };
        let (action, note) = self.retry_or_hint(&task.id, &rows, reason.as_deref(), paused)?;
        let note = match pr_note {
            // The retry already says the review cannot restart without a GitHub user.
            Some(p) if !note.contains(NO_GH_USER) => format!("{note} ({p})"),
            _ => note,
        };
        Ok(item(action, note))
    }

    fn pr_says(&self, gh: &Gh, task: &Task) -> PrSays {
        let Some(url) = pr_url_for(task) else {
            return PrSays::Nothing(None);
        };
        if gh.user().is_none() {
            return PrSays::Nothing(Some(format!("{NO_GH_USER}: the PR was not read")));
        }
        match gh.pr_state(&url) {
            Ok(Some(s)) if s.eq_ignore_ascii_case("MERGED") => PrSays::Merged(url),
            Ok(Some(s)) if s.eq_ignore_ascii_case("CLOSED") => PrSays::Closed,
            Ok(_) => PrSays::Nothing(None),
            Err(e) => PrSays::Nothing(Some(format!("could not read the PR: {e}"))),
        }
    }

    /// Move the card `blocked -> done`; `false` when it left Blocked meanwhile.
    fn finish_merged(&self, id: &str, url: &str, actor: &str) -> Result<bool> {
        let comment = format!("recheck: PR {url} is already merged");
        self.store.write(|tx| {
            match task_ops::move_to(tx, id, "done", actor, Some(&comment), None, Some("blocked")) {
                Err(StoreError::Conflict(_)) => Ok(false),
                other => other.map(|()| true),
            }
        })
    }

    /// Retry a transient review block now, or say what a person can do.
    fn retry_or_hint(
        &self,
        id: &str,
        rows: &[HistoryRow],
        reason: Option<&str>,
        paused: bool,
    ) -> Result<(&'static str, String)> {
        if transient_block(rows).is_some() {
            let Plan::Retry {
                reason,
                attempt,
                capped,
                ..
            } = plan(rows, chrono::Utc::now())
            else {
                return Ok((
                    "left",
                    format!(
                        "automatic retries spent ({MAX_RETRIES}): move the card to Testing and click \
Review & merge to try again"
                    ),
                ));
            };
            if paused {
                return Ok((
                    "left",
                    "automation is paused: the review retry waits until it resumes".into(),
                ));
            }
            if self.retry_review(id, &retry_comment(&reason, attempt, capped))? {
                return Ok((
                    "retried",
                    if capped {
                        format!("review restarted (attempt {attempt} of {MAX_RETRIES})")
                    } else {
                        format!("review restarted (attempt {attempt})")
                    },
                ));
            }
            let why = if self.card_account(id).is_none() {
                NO_GH_USER
            } else {
                "no PR, or the card left Blocked"
            };
            return Ok(("left", format!("the review could not restart ({why})")));
        }
        let note = match reason {
            Some(r) if r.starts_with(MAX_RUNS_BLOCK) => {
                "the review ran out of runs: move the card to Testing and click Review & merge \
to try again"
            }
            None => "no reason recorded: needs a person",
            Some(_) => "needs a person: read the reason, fix it, then move the card",
        };
        Ok(("left", note.into()))
    }
}

#[cfg(test)]
#[path = "recheck_tests.rs"]
mod tests;
