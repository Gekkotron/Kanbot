//! When a review starts (docs/BEHAVIOR.md, A.2.1): the refusal reasons of Review & merge,
//! the automatic review of a green Testing card in an Auto-merge project, and the GitHub
//! CI sweep for cards whose worker never reported a status (the cards it does not start a
//! review for go to [`super::waiting`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde_json::Value;

use super::queue::{ReviewService, Submitted};
use super::red_ci::prune_red_bases;
use super::{AUTO_KEY, Mode, REVIEW_KEY};
use crate::autopilot::discover::NO_GH_USER;
use crate::domain::ci::ci_state_buckets;
use crate::domain::provider::Provider;
use crate::ext::gh::Gh;
use crate::store::tasks::{ListQuery, Task};
use crate::store::{Result, command_ops, projects, settings, tasks};

/// The CI state of a PR whose checks GitHub could not give: it never starts a review and
/// never counts as "no checks".
pub const UNREAD: &str = "unknown";
/// Why an auto review was refused when the project is not Auto-merge.
pub const AUTO_MERGE_OFF: &str = "Auto-merge is off for this project";
/// Why an auto review was refused while automation is paused.
pub const PAUSED: &str = "automation is paused";

/// What [`ReviewService::start_auto_review`] did.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum AutoStart {
    /// A review was submitted.
    Submitted,
    /// The card would be reviewed but cannot be: Auto-merge off, automation paused, or a
    /// [`ReviewService::refusal`] reason.
    Refused(String),
    /// Nothing to start and nothing to say: the card left Testing, its PR changed, or its
    /// auto review already fired during this stay in Testing.
    Skipped,
}

/// The card's PR: the agent status's `pr_url`, else the first `pr` link.
pub fn pr_url_for(task: &Task) -> Option<String> {
    task.agent
        .as_ref()
        .and_then(|a| a.pr_url.clone())
        .filter(|u| !u.is_empty())
        .or_else(|| {
            task.links
                .iter()
                .find(|l| l.type_ == "pr")
                .map(|l| l.value.clone())
        })
}

impl ReviewService {
    /// Why Review & merge cannot start for this card, or `None`.
    pub fn refusal(&self, conn: &Connection, task: &Task) -> Result<Option<String>> {
        if task.archived_at.is_some() {
            return Ok(Some("card is archived".into()));
        }
        if task.status != "testing" {
            return Ok(Some(format!(
                "card must be in testing (is {})",
                task.status
            )));
        }
        if pr_url_for(task).is_none() {
            return Ok(Some("card has no PR (agent status or pr link)".into()));
        }
        if command_ops::get_job(conn, REVIEW_KEY, &task.id)?.is_some() {
            return Ok(Some(
                "a review is already queued or running for this card".into(),
            ));
        }
        if self.account_of(conn, &task.project_id).is_none() {
            return Ok(Some(NO_GH_USER.into()));
        }
        Ok(None)
    }

    /// Whether the board will still review this card by itself once its PR's CI is green
    /// (or has reported no checks for a while, [`super::waiting`]), `has_pr` saying whether
    /// the card has a PR: the conditions of [`Self::maybe_auto_review`] other than the CI
    /// state. `false` once the auto review of this stay in Testing has
    /// fired, even when it ended without merging: from then on the card waits for a click.
    pub fn auto_review_open(
        &self,
        conn: &Connection,
        task: &Task,
        has_pr: bool,
        auto_merge: bool,
        paused: bool,
    ) -> Result<bool> {
        if task.status != "testing" || task.archived_at.is_some() || !has_pr {
            return Ok(false);
        }
        if !auto_merge || paused || self.account_of(conn, &task.project_id).is_none() {
            return Ok(false);
        }
        Ok(command_ops::last_fired(conn, AUTO_KEY, &task.id, &task.moved_at)?.is_none())
    }

    /// Queue or start a review of `task`.
    pub fn submit_review(&self, task: &Task, mode: Mode) -> Result<Submitted> {
        self.submit(&task.id, &task.project_id, &task.title, mode)
    }

    /// A person clicked Review & merge: a `button` review on a fresh run budget, so a card
    /// whose earlier runs used it up (a green review that asked for this click, say) is
    /// reviewed instead of being moved to Blocked.
    pub fn submit_by_hand(&self, task: &Task) -> Result<Submitted> {
        self.submit_with(&task.id, &task.project_id, &task.title, Mode::Button, true)
    }

    fn load(&self, task_id: &str) -> Result<Option<Task>> {
        self.store
            .read(|c| tasks::get(c, &self.att_dir, task_id, Some(0)))
    }

    /// Submit an `auto` review when the project opted in and CI is green: the worker's
    /// status says so, or `github_ci` (`(pr_url, state)` read from GitHub) says `success`
    /// for the card's current PR. Fires at most once per stay in Testing (anchored on
    /// `moved_at`, which has 1 s resolution). `true` when a review was submitted. Never
    /// fails: a trigger must not break its caller.
    pub fn maybe_auto_review(&self, task_id: &str, github_ci: Option<(&str, &str)>) -> bool {
        match self.try_auto_review(task_id, github_ci) {
            Ok(submitted) => submitted,
            Err(e) => {
                tracing::warn!("auto review of {task_id} failed: {e}");
                false
            }
        }
    }

    fn try_auto_review(&self, task_id: &str, github_ci: Option<(&str, &str)>) -> Result<bool> {
        let started = self.auto_review_if(task_id, |task, url| {
            let worker_green = task
                .agent
                .as_ref()
                .is_some_and(|a| a.ci.as_deref() == Some("success"));
            worker_green || github_ci == Some((url, "success"))
        })?;
        Ok(started == AutoStart::Submitted)
    }

    /// Submit an `auto` review of the card whose current PR is `url`, on the conditions of
    /// [`Self::maybe_auto_review`] but CI: the sweep found that PR conflicting, or without
    /// checks for long enough ([`super::waiting`]), which says a refusal on the card.
    pub(super) fn start_auto_review(&self, task_id: &str, url: &str) -> Result<AutoStart> {
        self.auto_review_if(task_id, |_, current| current == url)
    }

    /// The auto review's conditions, with `ready(task, pr_url)` in place of green CI.
    fn auto_review_if(
        &self,
        task_id: &str,
        ready: impl FnOnce(&Task, &str) -> bool,
    ) -> Result<AutoStart> {
        let Some(task) = self.load(task_id)? else {
            return Ok(AutoStart::Skipped);
        };
        if task.status != "testing" || task.archived_at.is_some() {
            return Ok(AutoStart::Skipped);
        }
        let Some(url) = pr_url_for(&task) else {
            return Ok(AutoStart::Skipped);
        };
        if !ready(&task, &url) {
            return Ok(AutoStart::Skipped);
        }
        let (project, paused, refused, fired) = self.store.read(|c| {
            Ok((
                projects::get(c, &task.project_id)?,
                settings::current(c)?.automation_paused,
                self.refusal(c, &task)?,
                command_ops::last_fired(c, AUTO_KEY, &task.id, &task.moved_at)?,
            ))
        })?;
        let Some(project) = project else {
            return Ok(AutoStart::Skipped);
        };
        if fired.is_some() {
            return Ok(AutoStart::Skipped);
        }
        if !project.auto_merge {
            return Ok(AutoStart::Refused(AUTO_MERGE_OFF.into()));
        }
        if paused {
            return Ok(AutoStart::Refused(PAUSED.into()));
        }
        if let Some(why) = refused {
            return Ok(AutoStart::Refused(why));
        }
        Ok(match self.submit_auto(&task, None)? {
            Some(_) => AutoStart::Submitted,
            None => AutoStart::Skipped,
        })
    }

    /// Submit the `auto` review of `task` (with `reviewer`, when chosen) after recording its
    /// firing for this stay in Testing, both unless it fired already (`None`). Firing first,
    /// another sweep that reads the card in between skips it, instead of finding the job
    /// without the firing and saying the auto review was refused (T-567). A submit that
    /// fails forgets the firing, so a later sweep tries again.
    pub(super) fn submit_auto(
        &self,
        task: &Task,
        reviewer: Option<Provider>,
    ) -> Result<Option<Submitted>> {
        let (id, anchor) = (task.id.as_str(), task.moved_at.as_str());
        let claimed = self.store.write(|tx| {
            if command_ops::last_fired(tx, AUTO_KEY, id, anchor)?.is_some() {
                return Ok(false);
            }
            command_ops::record_firing(tx, AUTO_KEY, id, anchor)?;
            Ok(true)
        })?;
        if !claimed {
            return Ok(None);
        }
        let submitted = self.submit_with_reviewer(
            id,
            &task.project_id,
            &task.title,
            Mode::Auto,
            false,
            reviewer,
        );
        if submitted.is_err() {
            self.store
                .write(|tx| command_ops::forget_firing(tx, AUTO_KEY, id, anchor))?;
        }
        submitted.map(Some)
    }

    /// `(task id, PR url)` of the cards whose CI must be read from GitHub: Testing cards of
    /// Auto-merge projects with a PR whose worker status does not already say CI is green
    /// (that path triggers on its own), not yet auto-reviewed during this stay in Testing and
    /// with no review queued or running. `only` limits it to one card.
    pub fn github_candidates(&self, only: Option<&str>) -> Result<Vec<(String, String)>> {
        self.store.read(|c| {
            if settings::current(c)?.automation_paused {
                return Ok(Vec::new());
            }
            let mut out = Vec::new();
            for project in projects::list(c, false)?.iter().filter(|p| p.auto_merge) {
                let q = ListQuery {
                    status: Some("testing"),
                    project_id: Some(&project.id),
                    ..ListQuery::default()
                };
                for listed in tasks::list(c, &self.att_dir, &q)? {
                    if only.is_some_and(|id| id != listed.id) {
                        continue;
                    }
                    // The list carries no agent status; the full card does.
                    let Some(task) = tasks::get(c, &self.att_dir, &listed.id, Some(0))? else {
                        continue;
                    };
                    let green = task
                        .agent
                        .as_ref()
                        .is_some_and(|a| a.ci.as_deref() == Some("success"));
                    let Some(url) = pr_url_for(&task) else {
                        continue;
                    };
                    if green
                        || self.refusal(c, &task)?.is_some()
                        || command_ops::last_fired(c, AUTO_KEY, &task.id, &task.moved_at)?.is_some()
                    {
                        continue;
                    }
                    out.push((task.id.clone(), url));
                }
            }
            Ok(out)
        })
    }

    pub(super) fn gh(&self) -> Gh<'_> {
        Gh::new(
            &*self.cmd,
            self.cfg.path_appended(),
            self.cfg.gh_user.clone(),
        )
    }

    /// GitHub's CI state and checks of each PR, failing closed: no `gh` login or an error
    /// reads as [`UNREAD`] with no checks. Blocking: runs `gh`.
    fn github_ci(&self, gh: &Gh, urls: &[String]) -> Vec<(String, &'static str, Vec<Value>)> {
        if let Err(e) = gh.review_token() {
            tracing::warn!("auto review: no gh client: {e}");
            return urls
                .iter()
                .map(|u| (u.clone(), UNREAD, Vec::new()))
                .collect();
        }
        urls.iter()
            .map(|url| match gh.checks(url) {
                Ok(checks) => (url.clone(), ci_state_buckets(&checks), checks),
                Err(e) => {
                    tracing::warn!("auto review: gh pr checks {url} failed: {e}");
                    (url.clone(), UNREAD, Vec::new())
                }
            })
            .collect()
    }

    /// Start an auto review for each candidate whose PR is green on GitHub, and watch the
    /// others (A.2.1, [`super::waiting`]): conflicting or long without checks starts one
    /// too, long red or pending gets a comment. The ids of the cards a review was submitted
    /// for. Never fails.
    pub fn sweep_github_ci(&self, only: Option<&str>) -> Vec<String> {
        self.sweep_github_ci_at(only, Utc::now())
    }

    pub(super) fn sweep_github_ci_at(&self, only: Option<&str>, now: DateTime<Utc>) -> Vec<String> {
        if let Err(e) = self.store.write(|tx| prune_red_bases(tx)) {
            tracing::warn!("CI watch: could not prune the red bases: {e}");
        }
        let cands = match self.github_candidates(only) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("auto review sweep failed: {e}");
                return Vec::new();
            }
        };
        if cands.is_empty() {
            return Vec::new();
        }
        // Each card's PR is read as its project's account, each account's token once.
        let base = self.gh();
        let cands: Vec<(String, String, Gh)> = cands
            .into_iter()
            .map(|(id, url)| {
                let gh = self.gh_for_card(&base, &id);
                (id, url, gh)
            })
            .collect();
        let mut by_account: BTreeMap<Option<String>, Vec<String>> = BTreeMap::new();
        for (_, url, gh) in &cands {
            let urls = by_account.entry(gh.user().map(String::from)).or_default();
            if !urls.contains(url) {
                urls.push(url.clone());
            }
        }
        let mut reads = Vec::new();
        for (account, urls) in &by_account {
            let gh = base.as_user(account.as_deref());
            for (url, state, checks) in self.github_ci(&gh, urls) {
                reads.push((account.clone(), url, state, checks));
            }
        }
        let mut started = Vec::new();
        for (id, url, gh) in cands {
            let (state, checks) = reads
                .iter()
                .find(|(a, u, _, _)| a.as_deref() == gh.user() && *u == url)
                .map_or((UNREAD, &[][..]), |(_, _, s, c)| (*s, &c[..]));
            self.forget_red_base(&id, state);
            if self.maybe_auto_review(&id, Some((&url, state)))
                || self.watch_pr(&gh, &id, &url, state, checks, now)
            {
                started.push(id);
            }
        }
        started
    }

    /// Read one card's PR CI from GitHub in the background.
    pub fn check_github_soon(self: &Arc<Self>, task_id: &str) {
        let me = Arc::clone(self);
        let id = task_id.to_string();
        std::thread::spawn(move || {
            me.sweep_github_ci(Some(&id));
        });
    }
}

#[cfg(test)]
#[path = "auto_tests.rs"]
mod tests;
