//! A Testing or UAT card whose PR is named only in its description (docs/BEHAVIOR.md, A.2.1,
//! "PR in the description"). Cards written by hand or imported as a record of a PR often say
//! `PR #2: https://github.com/o/r/pull/2` without a `pr` link, and every sweep reads only the
//! agent status and the links, so such a card stays in its column for good. Each 60 s sweep,
//! on every project, links that PR; the CI sweep, the review and the merged-PR check then
//! treat the card like any other.
//!
//! Only record cards get it: a card an agent or a person worked on may cite a PR as context
//! ("follow-up of <url>"), and linking that one would let the merged-PR sweep close the card,
//! or the auto review merge a PR that is not the card's. See [`is_record`].

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use rusqlite::Connection;
use serde_json::json;

use super::auto::pr_url_for;
use super::queue::ReviewService;
use crate::domain::actor::REVIEW_ACTOR;
use crate::ext::checkout::ReviewGit;
use crate::store::tasks::{ListQuery, Task};
use crate::store::{Result, history, projects, settings, task_ops, tasks, workers};

/// The columns whose cards get the PR of their description.
const WATCHED: [&str; 2] = ["testing", "uat"];

fn pr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"https://github\.com/([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+)/pull/(\d+)")
            .expect("static regex")
    })
}

/// The one GitHub PR `text` names, as `https://github.com/<owner>/<repo>/pull/<n>`: with a
/// known `project_repo` (`owner/repo`) only that repo's PRs count. `None` when it names none
/// or several, so a card is never linked to the wrong PR.
pub fn described_pr(text: &str, project_repo: Option<&str>) -> Option<String> {
    let mut found: Vec<String> = Vec::new();
    for c in pr_re().captures_iter(text) {
        let repo = format!("{}/{}", &c[1], &c[2]);
        if project_repo.is_some_and(|p| !p.eq_ignore_ascii_case(&repo)) {
            continue;
        }
        let url = format!("https://github.com/{repo}/pull/{}", &c[3]);
        if !found.contains(&url) {
            found.push(url);
        }
    }
    match found.len() {
        1 => found.pop(),
        _ => None,
    }
}

/// Whether the card is a record of work done elsewhere: no agent ever reported on it (no agent
/// status, no worker row) and it never sat in a column other than Testing and UAT, so it was
/// created straight into one of them. Any other card gets its PR from whoever worked on it.
fn is_record(conn: &Connection, task: &Task) -> Result<bool> {
    if task.agent.is_some() || workers::current(conn, &task.id)?.is_some() {
        return Ok(false);
    }
    let watched = |s: &Option<String>| s.as_deref().is_none_or(|s| WATCHED.contains(&s));
    Ok(history::for_task(conn, &task.id, None)?
        .iter()
        .all(|row| watched(&row.from_status) && watched(&row.to_status)))
}

/// The card comment once its PR is linked.
fn linked_comment(url: &str) -> String {
    let number = url.rsplit('/').next().unwrap_or("?");
    format!("🔗 PR #{number} linked from the description")
}

impl ReviewService {
    /// Link the PR named in the description of every watched card that has none; the ids
    /// linked. Skipped while automation is paused. Never fails. Blocking: runs `git remote
    /// get-url` once per project with a path.
    pub fn link_described_prs(&self) -> Vec<String> {
        match self.try_link_described() {
            Ok(linked) => linked,
            Err(e) => {
                tracing::warn!("PR-in-description sweep failed: {e}");
                Vec::new()
            }
        }
    }

    /// The watched record cards with no PR whose description mentions GitHub, by project
    /// path.
    fn described_candidates(&self) -> Result<Vec<(Option<String>, Vec<Task>)>> {
        self.store.read(|c| {
            if settings::current(c)?.automation_paused {
                return Ok(Vec::new());
            }
            let mut out = Vec::new();
            for project in projects::list(c, false)? {
                let mut cards = Vec::new();
                for status in WATCHED {
                    let q = ListQuery {
                        status: Some(status),
                        project_id: Some(&project.id),
                        ..ListQuery::default()
                    };
                    for listed in tasks::list(c, &self.att_dir, &q)? {
                        if !listed.description.contains("github.com/") {
                            continue;
                        }
                        // The list carries no agent status; the full card does.
                        let Some(task) = tasks::get(c, &self.att_dir, &listed.id, Some(0))? else {
                            continue;
                        };
                        if pr_url_for(&task).is_none() && is_record(c, &task)? {
                            cards.push(task);
                        }
                    }
                }
                if !cards.is_empty() {
                    let path = project.path.filter(|p| !p.is_empty());
                    out.push((path, cards));
                }
            }
            Ok(out)
        })
    }

    fn try_link_described(&self) -> Result<Vec<String>> {
        let projects = self.described_candidates()?;
        if projects.is_empty() {
            return Ok(Vec::new());
        }
        let git = ReviewGit::new(&*self.cmd, Path::new("."), Vec::new());
        let mut repos: HashMap<String, Option<String>> = HashMap::new();
        let mut linked = Vec::new();
        for (path, cards) in projects {
            let repo = path.and_then(|p| {
                repos
                    .entry(p)
                    .or_insert_with_key(|p| git.origin_repo(Path::new(p)))
                    .clone()
            });
            for task in cards {
                let Some(url) = described_pr(&task.description, repo.as_deref()) else {
                    continue;
                };
                if self.link_pr(&task, &url)? {
                    tracing::info!("review: {}: linked {url} from the description", task.id);
                    linked.push(task.id);
                }
            }
        }
        Ok(linked)
    }

    /// Add the `pr` link and say so on the card; `false` when it got a PR, left its column
    /// or was taken by an agent meanwhile.
    fn link_pr(&self, task: &Task, url: &str) -> Result<bool> {
        let added = self.store.write(|tx| {
            let Some(now) = tasks::get(tx, &self.att_dir, &task.id, Some(0))? else {
                return Ok(false);
            };
            if now.status != task.status
                || now.archived_at.is_some()
                || pr_url_for(&now).is_some()
                || !is_record(tx, &now)?
            {
                return Ok(false);
            }
            if !task_ops::add_link(tx, &task.id, "pr", url)? {
                return Ok(false);
            }
            task_ops::comment(tx, &task.id, &linked_comment(url), REVIEW_ACTOR)?;
            Ok(true)
        })?;
        if added {
            self.hub.publish(json!({
                "type": "task", "id": task.id, "project_id": task.project_id, "action": "link"
            }));
        }
        Ok(added)
    }
}

#[cfg(test)]
#[path = "described_tests.rs"]
mod tests;
