//! The review runner: green CI, a headless review, at most two fix rounds, then merge or
//! block (docs/BEHAVIOR.md, A.2.3). All branching lives here and in its siblings
//! (`ci`, `fix`, `merge`); the wrappers in `ext/` only run commands. The merge gate fails
//! closed: anything unexpected ends as a card comment or Blocked, never a merge.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

use regex::Regex;
use serde_json::Value;

use super::Mode;
use super::board::Board;
use super::config::ReviewConfig;
use super::core::{self, Verdict};
use super::deps::Installer;
use crate::ext::checkout::ReviewGit;
use crate::ext::claude::{Claude, ClaudeError, ClaudeOut};
use crate::ext::gh::Gh;
use crate::ext::gh_pr::Pr;

pub const POLL_SEC: f64 = 30.0;
pub const CI_DEADLINE_SEC: f64 = 1800.0;
pub const RERUN_GRACE_SEC: f64 = 120.0;
pub const RUN_DEADLINE_SEC: f64 = 7200.0;
pub const MAX_FIX_ROUNDS: u32 = 2;
pub const STALE_POLLS: u32 = 6;
/// Exit code of a run that should be tried again later: it is not counted as a run.
pub const EXIT_RETRY_LATER: i32 = 75;

/// Time, so tests need not wait.
pub trait Clock {
    /// Seconds since some fixed point.
    fn now(&self) -> f64;
    fn sleep(&self, secs: f64);
}

pub struct RealClock(Instant);

impl RealClock {
    pub fn new() -> Self {
        RealClock(Instant::now())
    }
}

impl Default for RealClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for RealClock {
    fn now(&self) -> f64 {
        self.0.elapsed().as_secs_f64()
    }

    fn sleep(&self, secs: f64) {
        std::thread::sleep(std::time::Duration::from_secs_f64(secs));
    }
}

/// Why a run stopped before the merge.
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    /// A normal end with this exit code (0 handled, 75 retry later).
    Exit(i32),
    /// Move the card to Blocked with this reason.
    Block(String),
    /// Something unexpected: comment and exit 1.
    Crash(String),
}

impl From<String> for Stop {
    fn from(e: String) -> Self {
        Stop::Crash(e)
    }
}

pub type Flow<T> = Result<T, Stop>;

/// Everything a run talks to.
pub struct Tools<'a> {
    pub board: &'a dyn Board,
    pub gh: &'a Gh<'a>,
    pub git: &'a ReviewGit<'a>,
    pub claude: &'a Claude<'a>,
    pub clock: &'a dyn Clock,
    pub installer: &'a Installer,
}

pub struct Run<'a> {
    pub(super) t: Tools<'a>,
    pub(super) cfg: &'a ReviewConfig,
    pub(super) task_id: String,
    pub(super) mode: Mode,
    pub(super) run_dir: PathBuf,
    pub(super) method: String,
    pub(super) started: f64,
    pub(super) rounds: u32,
    pub(super) reviews: u32,
    pub(super) head_moves: u32,
    pub(super) push_rejections: u32,
    pub(super) reran: HashSet<String>,
    pub(super) had_checks: bool,
    pub(super) url: String,
    pub(super) head: String,
    pub(super) repo_path: PathBuf,
    pub(super) project_id: String,
    pub(super) wt: Option<PathBuf>,
}

fn pr_url_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^https://github\.com/([^/]+)/([^/]+)/pull/(\d+)/?$").expect("static regex")
    })
}

fn text<'v>(v: &'v Value, key: &str) -> &'v str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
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

impl<'a> Run<'a> {
    pub fn new(
        t: Tools<'a>,
        cfg: &'a ReviewConfig,
        task_id: &str,
        mode: Mode,
        run_dir: &Path,
    ) -> Self {
        let started = t.clock.now();
        Run {
            t,
            cfg,
            task_id: task_id.to_string(),
            mode,
            run_dir: run_dir.to_path_buf(),
            method: "merge".into(),
            started,
            rounds: 0,
            reviews: 0,
            head_moves: 0,
            push_rejections: 0,
            reran: HashSet::new(),
            had_checks: false,
            url: String::new(),
            head: String::new(),
            repo_path: PathBuf::new(),
            project_id: String::new(),
            wt: None,
        }
    }

    // --- small helpers ---------------------------------------------------

    /// A line in `runner.log` of the run dir and on stderr.
    pub(super) fn log(&self, msg: &str) {
        eprintln!("{msg}");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.run_dir.join("runner.log"))
        {
            let _ = writeln!(f, "{msg}");
        }
    }

    pub(super) fn say(&self, text: &str) {
        self.t.board.comment(&self.task_id, text);
    }

    pub(super) fn wt(&self) -> &Path {
        self.wt.as_deref().unwrap_or_else(|| Path::new("."))
    }

    pub(super) fn head_sha(&self) -> Flow<String> {
        Ok(self.t.git.head_sha(self.wt())?)
    }

    pub(super) fn refresh(&self) -> Flow<()> {
        Ok(self.t.git.refresh(self.wt(), &self.head)?)
    }

    pub(super) fn check_deadline(&self) -> Flow<()> {
        if self.t.clock.now() - self.started > RUN_DEADLINE_SEC {
            return Err(Stop::Block("review: run exceeded 2 h".into()));
        }
        Ok(())
    }

    /// The PR as it is now. A merged PR finishes the card; a closed one blocks it; a draft
    /// ends the run.
    pub(super) fn fresh_pr(&self) -> Flow<Pr> {
        let pr = self.t.gh.pr(&self.url)?;
        if pr.state == "MERGED" {
            self.move_done(&format!("✅ PR #{} was already merged", pr.number));
            return Err(Stop::Exit(0));
        }
        if pr.state != "OPEN" {
            return Err(Stop::Block(format!(
                "review: PR #{} was closed without merging",
                pr.number
            )));
        }
        if pr.is_draft {
            self.say(&format!(
                "review: PR #{} is a draft, nothing to do",
                pr.number
            ));
            return Err(Stop::Exit(0));
        }
        Ok(pr)
    }

    pub(super) fn auto_enabled(&self) -> Flow<bool> {
        let project = self.t.board.project(&self.project_id)?;
        Ok(project
            .get("auto_merge")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    /// The card, or an end of the run when it left Testing.
    pub(super) fn check_card(&self) -> Flow<Value> {
        let card = self.t.board.task(&self.task_id)?;
        if text(&card, "status") != "testing" || !card["archived_at"].is_null() {
            self.say("review: card left Testing, stopping");
            return Err(Stop::Exit(0));
        }
        Ok(card)
    }

    /// An exit 75 when claude's failure says a usage or rate limit was hit.
    pub(super) fn usage_limit_check(&self, out: &ClaudeOut) -> Flow<()> {
        if out.failed() && core::is_usage_limit(&format!("{} {}", out.result(), out.stderr)) {
            self.say("review: Claude usage limit reached, click Review & merge to retry");
            return Err(Stop::Exit(EXIT_RETRY_LATER));
        }
        Ok(())
    }

    pub(super) fn claude_result(r: Result<ClaudeOut, ClaudeError>) -> Flow<ClaudeOut> {
        r.map_err(|e| match e {
            ClaudeError::Unavailable => Stop::Block("review: claude CLI not found".into()),
            ClaudeError::Timeout => Stop::Block("review: claude timed out".into()),
            ClaudeError::Spawn(e) => Stop::Crash(format!("claude could not start: {e}")),
        })
    }

    /// Testing -> Done with `done` as the comment; a plain comment when the card left
    /// Testing, and a note when the move itself failed.
    pub(super) fn move_done(&self, done: &str) {
        match self.t.board.move_to(&self.task_id, "done", done, "testing") {
            Ok(true) => {}
            Ok(false) => self.say(done),
            Err(e) => {
                self.log(&format!("could not move the card to done: {e}"));
                self.say(&format!("{done} (could not move the card: {e})"));
            }
        }
    }

    fn block(&self, reason: &str) {
        match self
            .t
            .board
            .move_to(&self.task_id, "blocked", reason, "testing")
        {
            Ok(true) => {}
            _ => self.say(reason),
        }
    }

    // --- phases ----------------------------------------------------------

    fn start(&mut self) -> Flow<()> {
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

    fn loop_(&mut self) -> Flow<()> {
        loop {
            self.check_deadline()?;
            self.check_card()?;
            let mut pr = self.fresh_pr()?;
            if pr.mergeable == "CONFLICTING" && pr.head_ref_oid != self.head_sha()? {
                match self.settle_pr()? {
                    Some(fresh) => pr = fresh,
                    None => continue,
                }
            }
            if pr.mergeable == "CONFLICTING" {
                let base = &pr.base_ref_name;
                self.fix_round(
                    &format!(
                        "This PR conflicts with {base}. Resolve the merge conflicts: merge \
origin/{base} into this checkout (git fetch origin {base}; a merge commit, never a rebase) \
and resolve them."
                    ),
                    &format!("merge conflicts with {base}"),
                )?;
                continue;
            }
            let (state, checks) = self.wait_ci()?;
            if state == "failure" {
                let failures = self.ci_failure_text(&checks);
                self.fix_round(
                    &format!("CI is failing on this PR. Fix the failures below.\n\n{failures}"),
                    &failures,
                )?;
                continue;
            }
            let reviewed = self.head_sha()?;
            self.reviews += 1;
            let out = Self::claude_result(self.t.claude.review(
                self.wt(),
                &self.url,
                pr.number,
                &self.run_dir,
                self.reviews,
            ))?;
            self.usage_limit_check(&out)?;
            let findings = match core::parse_verdict(&out.value) {
                Verdict::Findings(f) => f,
                Verdict::Unreadable(why) => {
                    return Err(Stop::Block(format!(
                        "review: could not read the review verdict: {why}"
                    )));
                }
            };
            self.say(&core::findings_comment(self.reviews, &findings));
            let must_fix = core::blocking(&findings);
            if !must_fix.is_empty() {
                let listed = core::findings_text(&must_fix);
                self.fix_round(
                    &format!("Fix these blocking review findings on this PR:\n{listed}"),
                    &listed,
                )?;
                continue;
            }
            if self.merge(&reviewed)? {
                return Ok(());
            }
        }
    }

    /// Mergeability of a PR whose head differs from ours is stale: poll, bounded. The
    /// refreshed PR once its head matches ours; `None` after re-syncing our checkout to a
    /// head that moved under us.
    fn settle_pr(&self) -> Flow<Option<Pr>> {
        let sha = self.head_sha()?;
        for _ in 0..STALE_POLLS {
            self.t.clock.sleep(POLL_SEC);
            let pr = self.fresh_pr()?;
            if pr.head_ref_oid == sha {
                return Ok(Some(pr));
            }
        }
        self.refresh()?;
        Ok(None)
    }

    /// Run to the end and return the exit code. The checkout is always removed.
    pub fn run(&mut self) -> i32 {
        let end = self.start().and_then(|()| self.loop_());
        let code = match end {
            Ok(()) => 0,
            Err(Stop::Exit(code)) => code,
            Err(Stop::Block(reason)) => {
                self.log(&reason);
                self.block(&reason);
                0
            }
            Err(Stop::Crash(e)) => {
                self.log(&format!("runner crashed: {e}"));
                self.say(&format!("review: runner crashed: {e}"));
                1
            }
        };
        if let Some(wt) = self.wt.take() {
            self.t.git.remove(&self.repo_path, &wt);
        }
        code
    }
}

#[cfg(test)]
#[path = "fix_tests.rs"]
mod fix_tests;
#[cfg(test)]
#[path = "flow_tests.rs"]
mod tests;
