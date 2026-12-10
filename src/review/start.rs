//! The first phase of the review runner (docs/BEHAVIOR.md, A.2.3, `start()`): which card and
//! PR, who owns it, the merge method and the checkout.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use super::Mode;
use super::flow::{Flow, Run, Stop, text};

/// What `git fetch` says when the branch is gone from the remote: waiting won't bring it back,
/// so the block is not retried (A.2.8).
pub(super) const MISSING_REMOTE_REF: &str = "couldn't find remote ref";

fn pr_url_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^https://github\.com/([^/]+)/([^/]+)/pull/(\d+)/?$").expect("static regex")
    })
}

/// Every PR of the card: the agent status first, then the `pr` links, without repeats.
fn pr_urls(card: &Value) -> Vec<String> {
    let agent = card
        .get("agent")
        .and_then(|a| a.get("pr_url"))
        .and_then(Value::as_str);
    let links = card
        .get("links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|l| text(l, "type") == "pr")
        .map(|l| text(l, "value"));
    let mut out: Vec<String> = Vec::new();
    for u in agent.into_iter().chain(links) {
        if !u.is_empty() && !out.iter().any(|o| o == u) {
            out.push(u.to_string());
        }
    }
    out
}

/// `owner/repo` of a PR URL.
fn repo_of(url: &str) -> Option<String> {
    pr_url_re()
        .captures(url)
        .map(|c| format!("{}/{}", &c[1], &c[2]))
}

/// The number of a GitHub PR URL.
pub(super) fn pr_number(url: &str) -> Option<String> {
    pr_url_re().captures(url).map(|c| c[3].to_string())
}

/// The PR to review and the PRs of other repos than `project_repo` (the project's origin).
/// A card can carry PRs of several repos; only one of the project's own can be checked out
/// and merged here. With no known project repo, the first PR, as before.
pub(super) fn split_prs(
    urls: &[String],
    project_repo: Option<&str>,
) -> (Option<String>, Vec<String>) {
    let Some(project_repo) = project_repo else {
        return (urls.first().cloned(), Vec::new());
    };
    let (elsewhere, ours): (Vec<String>, Vec<String>) = urls
        .iter()
        .cloned()
        .partition(|u| repo_of(u).is_some_and(|r| !r.eq_ignore_ascii_case(project_repo)));
    (ours.into_iter().next(), elsewhere)
}

impl Run<'_> {
    pub(super) fn start(&mut self) -> Flow<()> {
        self.method = self.cfg.merge_method.clone().unwrap_or_default();
        let card = self.t.board.task(&self.task_id)?;
        let status = text(&card, "status");
        let archived = !card["archived_at"].is_null();
        if self.mode.on_demand() && archived {
            self.say("review: card is archived, nothing to do");
            return Err(Stop::Exit(0));
        }
        if !self.mode.on_demand() && (status != "testing" || archived) {
            let note = if archived { " (archived)" } else { "" };
            self.say(&format!("review: card is {status}{note}, not Testing"));
            return Err(Stop::Exit(0));
        }
        let urls = pr_urls(&card);
        if urls.is_empty() {
            self.say("review: card has no PR");
            return Err(Stop::Exit(0));
        }
        self.project_id = text(&card, "project_id").to_string();
        let project = self.t.board.project(&self.project_id)?;
        let path = text(&project, "path").to_string();
        let project_repo = (!path.is_empty())
            .then(|| self.t.git.origin_repo(Path::new(&path)))
            .flatten();
        let (url, elsewhere) = split_prs(&urls, project_repo.as_deref());
        let mut notes: Vec<String> = elsewhere
            .iter()
            .map(|u| format!("review: PR in another repo, review it there: {u}"))
            .collect();
        let Some(url) = url else {
            let repo = project_repo.unwrap_or_default();
            notes.push(format!(
                "review: no PR of {repo} on this card, nothing to merge"
            ));
            self.say(&notes.join("\n"));
            return Err(Stop::Exit(0));
        };
        if !notes.is_empty() {
            self.say(&notes.join("\n"));
        }
        let user = self.cfg.gh_user.as_deref().unwrap_or("");
        let caps = pr_url_re().captures(&url);
        if !caps
            .as_ref()
            .is_some_and(|c| c[1].eq_ignore_ascii_case(user))
        {
            let repo = caps.map_or_else(|| url.clone(), |c| format!("{}/{}", &c[1], &c[2]));
            self.say(&format!("review: refused, {repo} is not owned by {user}"));
            return Err(Stop::Exit(0));
        }
        if self.mode == Mode::Auto && !self.auto_enabled()? {
            self.say("review: auto-merge was turned off, not merging");
            return Err(Stop::Exit(0));
        }
        self.url = url;
        let pr = self.fresh_pr()?;
        if path.is_empty() {
            return Err(Stop::Block("review: project has no local path".into()));
        }
        // On demand nothing is merged: no merge method needed.
        if !self.mode.on_demand() {
            if !self.method.is_empty() && !matches!(self.method.as_str(), "merge" | "squash") {
                return Err(Stop::Block(format!(
                    "review: invalid KANBAN_MERGE_METHOD '{}'",
                    self.method
                )));
            }
            self.method = self.pick_method()?;
        }
        self.repo_path = PathBuf::from(path);
        self.head = pr.head_ref_name;
        match self.t.git.checkout(&self.repo_path, &self.head) {
            Ok(wt) => self.wt = Some(wt),
            Err(e) if e.contains(MISSING_REMOTE_REF) => {
                return Err(Stop::Block(format!(
                    "review: the PR branch {} is missing on the remote: check the PR (closed \
with its branch deleted, or the wrong PR linked), re-link it, then move the card to Testing",
                    self.head
                )));
            }
            Err(e) => {
                let short: String = e.chars().take(300).collect();
                return Err(Stop::Block(format!(
                    "review: could not check out the PR branch: {short}"
                )));
            }
        }
        Ok(())
    }

    /// The preferred method if the repository allows it, else the first one it allows.
    fn pick_method(&self) -> Flow<String> {
        let preferred = self.method.clone();
        let allowed = match self.t.gh.merge_methods(&self.url) {
            Ok(a) => a,
            Err(e) => {
                self.log(&format!(
                    "could not read the merge methods of {}: {e}",
                    self.url
                ));
                return Ok(if preferred.is_empty() {
                    "merge".into()
                } else {
                    preferred
                });
            }
        };
        let mut order: Vec<&str> = Vec::new();
        if !preferred.is_empty() {
            order.push(&preferred);
        }
        order.extend(["merge", "squash"].into_iter().filter(|m| *m != preferred));
        order
            .into_iter()
            .find(|m| allowed.contains(m))
            .map(String::from)
            .ok_or_else(|| {
                Stop::Block(
                    "review: the repository allows only rebase merges, and the review never rebases"
                        .into(),
                )
            })
    }
}

#[cfg(test)]
#[path = "start_tests.rs"]
mod tests;
