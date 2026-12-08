//! The first phase of the review runner (docs/BEHAVIOR.md, A.2.3, `start()`): which card and
//! PR, who owns it, the merge method and the checkout.

use std::path::PathBuf;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use super::Mode;
use super::flow::{Flow, Run, Stop, text};

fn pr_url_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^https://github\.com/([^/]+)/([^/]+)/pull/(\d+)/?$").expect("static regex")
    })
}

/// The card's PR: the agent status first, else the first `pr` link.
fn pr_url(card: &Value) -> Option<String> {
    let agent = card
        .get("agent")
        .and_then(|a| a.get("pr_url"))
        .and_then(Value::as_str)
        .filter(|u| !u.is_empty());
    let link = || {
        card.get("links")?
            .as_array()?
            .iter()
            .find(|l| text(l, "type") == "pr")
            .map(|l| text(l, "value").to_string())
    };
    agent.map(String::from).or_else(link)
}

impl Run<'_> {
    pub(super) fn start(&mut self) -> Flow<()> {
        self.method = self.cfg.merge_method.clone().unwrap_or_default();
        let card = self.t.board.task(&self.task_id)?;
        let status = text(&card, "status");
        let archived = !card["archived_at"].is_null();
        if status != "testing" || archived {
            let note = if archived { " (archived)" } else { "" };
            self.say(&format!("review: card is {status}{note}, not Testing"));
            return Err(Stop::Exit(0));
        }
        let Some(url) = pr_url(&card) else {
            self.say("review: card has no PR");
            return Err(Stop::Exit(0));
        };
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
        self.project_id = text(&card, "project_id").to_string();
        if self.mode == Mode::Auto && !self.auto_enabled()? {
            self.say("review: auto-merge was turned off, not merging");
            return Err(Stop::Exit(0));
        }
        self.url = url;
        let pr = self.fresh_pr()?;
        let project = self.t.board.project(&self.project_id)?;
        let path = text(&project, "path");
        if path.is_empty() {
            return Err(Stop::Block("review: project has no local path".into()));
        }
        if !self.method.is_empty() && !matches!(self.method.as_str(), "merge" | "squash") {
            return Err(Stop::Block(format!(
                "review: invalid KANBAN_MERGE_METHOD '{}'",
                self.method
            )));
        }
        self.method = self.pick_method()?;
        self.repo_path = PathBuf::from(path);
        self.head = pr.head_ref_name;
        match self.t.git.checkout(&self.repo_path, &self.head) {
            Ok(wt) => self.wt = Some(wt),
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
