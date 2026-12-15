//! A PR merged on GitHub by a person finishes its card (docs/BEHAVIOR.md, A.2.1, "Merged on
//! GitHub"). The review moves a card to Done only when it merges the PR itself or finds it
//! already merged; a PR a person merges after `🛡 ... needs your merge` would otherwise leave
//! its card in Testing for good. Each 60 s sweep reads the project PR of every Testing and UAT
//! card and moves the merged ones to Done; the sync then cleans up their worktrees. A PR in a
//! repository the board's GitHub account cannot see is read hourly, as the sync's lookup does,
//! sharing its record (the memo's `pr_denied`, `autopilot/pr_lookup.rs`).

use std::collections::HashMap;
use std::path::Path;

use super::REVIEW_KEY;
use super::queue::ReviewService;
use super::start::{pr_number, split_prs};
use crate::autopilot::pr_lookup::{clear_denial, is_repo_denied, lookup_due, record_denial};
use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::time::now_iso;
use crate::ext::checkout::ReviewGit;
use crate::store::tasks::{ListQuery, Task};
use crate::store::{
    Result, StoreError, command_ops, projects, settings, task_ops, tasks, worker_sync,
};

/// The columns a card leaves for Done when its PR is merged.
const WATCHED: [&str; 2] = ["testing", "uat"];

/// A watched card to read: the card, its project's local path, and when the board's GitHub
/// account was last refused its repository.
struct Candidate {
    task: Task,
    path: Option<String>,
    denied: Option<String>,
}

/// Every PR of the card: the agent status first, then the `pr` links, without repeats (the
/// order the review runner takes them in).
fn card_prs(task: &Task) -> Vec<String> {
    let agent = task.agent.as_ref().and_then(|a| a.pr_url.clone());
    let links = task
        .links
        .iter()
        .filter(|l| l.type_ == "pr")
        .map(|l| l.value.clone());
    let mut out: Vec<String> = Vec::new();
    for u in agent.into_iter().chain(links) {
        if !u.is_empty() && !out.contains(&u) {
            out.push(u);
        }
    }
    out
}

impl ReviewService {
    /// Move every watched card whose project PR is merged on GitHub to Done; the ids moved.
    /// Skipped while automation is paused; a card without a GitHub account (its project's
    /// or the board's) is skipped. Never fails. Blocking:
    /// runs `gh` (and `git remote get-url` once per project).
    pub fn sweep_merged_prs(&self) -> Vec<String> {
        self.sweep_merged_prs_at(&now_iso())
    }

    /// [`Self::sweep_merged_prs`] at the time `now` (ISO 8601).
    pub(crate) fn sweep_merged_prs_at(&self, now: &str) -> Vec<String> {
        match self.try_sweep_merged(now) {
            Ok(moved) => moved,
            Err(e) => {
                tracing::warn!("merged PR sweep failed: {e}");
                Vec::new()
            }
        }
    }

    /// The watched cards with a PR and no review queued or running (that review finds a
    /// merged PR itself).
    fn merged_candidates(&self) -> Result<Vec<Candidate>> {
        self.store.read(|c| {
            if settings::current(c)?.automation_paused {
                return Ok(Vec::new());
            }
            let mut paths: HashMap<String, Option<String>> = HashMap::new();
            let mut out = Vec::new();
            for status in WATCHED {
                let q = ListQuery {
                    status: Some(status),
                    ..ListQuery::default()
                };
                for listed in tasks::list(c, &self.att_dir, &q)? {
                    if command_ops::get_job(c, REVIEW_KEY, &listed.id)?.is_some() {
                        continue;
                    }
                    // The list carries no agent status; the full card does.
                    let Some(task) = tasks::get(c, &self.att_dir, &listed.id, Some(0))? else {
                        continue;
                    };
                    if card_prs(&task).is_empty() {
                        continue;
                    }
                    let path = match paths.get(&task.project_id) {
                        Some(p) => p.clone(),
                        None => {
                            let p = projects::get(c, &task.project_id)?
                                .and_then(|p| p.path)
                                .filter(|p| !p.is_empty());
                            paths.insert(task.project_id.clone(), p.clone());
                            p
                        }
                    };
                    let denied = worker_sync::get(c, &task.id)?.and_then(|m| m.pr_denied);
                    out.push(Candidate { task, path, denied });
                }
            }
            Ok(out)
        })
    }

    fn try_sweep_merged(&self, now: &str) -> Result<Vec<String>> {
        let cards = self.merged_candidates()?;
        if cards.is_empty() {
            return Ok(Vec::new());
        }
        let base = self.gh();
        let git = ReviewGit::new(&*self.cmd, Path::new("."), Vec::new());
        let mut repos: HashMap<String, Option<String>> = HashMap::new();
        let mut moved = Vec::new();
        for Candidate { task, path, denied } in cards {
            // Read as the card's project account; none at all (B.1.9): not read.
            let gh = self.gh_for_card(&base, &task.id);
            if gh.user().is_none() {
                continue;
            }
            let repo = match path {
                Some(p) => repos
                    .entry(p)
                    .or_insert_with_key(|p| git.origin_repo(Path::new(p)))
                    .clone(),
                None => None,
            };
            // Only the project repo's PR counts, as for the review (a card may carry PRs of
            // other repos too).
            let (Some(url), _) = split_prs(&card_prs(&task), repo.as_deref()) else {
                continue;
            };
            let Some(number) = pr_number(&url) else {
                continue;
            };
            // The account cannot see the repository: wait the hour, as the sync does.
            if !lookup_due(denied.as_deref(), now) {
                continue;
            }
            match gh.pr_state(&url) {
                Ok(s) => {
                    if denied.is_some() {
                        self.store.write(|tx| clear_denial(tx, &task.id))?;
                    }
                    if !s.is_some_and(|s| s.eq_ignore_ascii_case("MERGED")) {
                        continue;
                    }
                }
                Err(e) if is_repo_denied(&e) => {
                    tracing::warn!(
                        "merged PR sweep: {} {url}: the GitHub account cannot see the \
                         repository; next try in 1 h: {e}",
                        task.id
                    );
                    let user = gh.user();
                    self.store
                        .write(|tx| record_denial(tx, &task.id, now, user, &e, REVIEW_ACTOR))?;
                    continue;
                }
                Err(e) => {
                    tracing::warn!("merged PR sweep: {} {url}: {e}", task.id);
                    continue;
                }
            }
            if self.finish_merged_on_github(&task, &number)? {
                moved.push(task.id);
            }
        }
        Ok(moved)
    }

    /// Move the card from its column to Done; `false` when it left that column meanwhile.
    fn finish_merged_on_github(&self, task: &Task, number: &str) -> Result<bool> {
        let comment = format!("✅ PR #{number} was merged on GitHub");
        self.store.write(|tx| {
            match task_ops::move_to(
                tx,
                &task.id,
                "done",
                REVIEW_ACTOR,
                Some(&comment),
                None,
                Some(&task.status),
            ) {
                Err(StoreError::Conflict(_)) => Ok(false),
                other => other.map(|()| true),
            }
        })
    }
}

#[cfg(test)]
#[path = "merged_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "merged_denied_tests.rs"]
mod denied_tests;
