//! The review runner: green CI, a headless review, bounded fix rounds, then merge or
//! block (docs/BEHAVIOR.md, A.2.3). All branching lives here and in its siblings
//! (`ci`, `fix`, `merge`); the wrappers in `ext/` only run commands. The merge gate fails
//! closed: anything unexpected ends as a card comment or Blocked, never a merge.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::Mode;
use super::board::Board;
pub use super::clock::{Clock, RealClock};
use super::config::ReviewConfig;
use super::core::{self, Verdict};
use super::deps::Installer;
use super::fix::Budget;
use super::rereview::Rereview;
use crate::ext::checkout::ReviewGit;
use crate::ext::claude::{Claude, ClaudeError, ClaudeOut};
use crate::ext::gh::Gh;
use crate::ext::gh_net::is_network_error;
use crate::ext::gh_pr::Pr;

pub const POLL_SEC: f64 = 30.0;
pub const CI_DEADLINE_SEC: f64 = 1800.0;
pub const RERUN_GRACE_SEC: f64 = 120.0;
pub const RUN_DEADLINE_SEC: f64 = 7200.0;
pub const STALE_POLLS: u32 = 6;
/// Exit code of a run that should be tried again later: it is not counted as a run.
pub const EXIT_RETRY_LATER: i32 = 75;
/// A run that ended on a network or GitHub blip blocks with this, then `: <error>`; the
/// transient retry (A.2.8) brings the card back.
pub const NETWORK_BLOCK: &str = "review: network error";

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
    /// Of those, the rounds that only merged the base branch.
    pub(super) merge_rounds: u32,
    pub(super) reviews: u32,
    pub(super) head_moves: u32,
    pub(super) push_rejections: u32,
    pub(super) reran: HashSet<String>,
    pub(super) runner_reruns: u32,
    pub(super) had_checks: bool,
    /// When the run last pushed (clock seconds): the checks of that push may not show yet.
    pub(super) pushed_at: Option<f64>,
    /// The PR conflicted at merge time: take the conflict step even if `mergeable` is stale.
    pub(super) merge_conflict: bool,
    /// The PR's diff as last reviewed clean, kept by a conflict at merge time.
    pub(super) reviewed_diff: Option<String>,
    /// The last review's blocking findings and the sha it reviewed, while a code fix round
    /// for them is under way: the next review checks only the change since then (T-529).
    /// A merge round clears it.
    pub(super) rereview: Option<Rereview>,
    pub(super) url: String,
    pub(super) head: String,
    pub(super) repo_path: PathBuf,
    pub(super) project_id: String,
    pub(super) wt: Option<PathBuf>,
    /// The person's brief of a `fix` run.
    pub(super) brief: Option<String>,
}

pub(super) fn text<'v>(v: &'v Value, key: &str) -> &'v str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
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
            merge_rounds: 0,
            reviews: 0,
            head_moves: 0,
            push_rejections: 0,
            reran: HashSet::new(),
            runner_reruns: 0,
            had_checks: false,
            pushed_at: None,
            merge_conflict: false,
            reviewed_diff: None,
            rereview: None,
            url: String::new(),
            head: String::new(),
            repo_path: PathBuf::new(),
            project_id: String::new(),
            wt: None,
            brief: None,
        }
    }

    // --- small helpers ---------------------------------------------------

    /// A line in `runner.log` of the run dir, and in `review.log` with the time and card.
    pub(super) fn log(&self, msg: &str) {
        tracing::info!("{msg}");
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

    /// The card, or an end of the run when it left Testing (on demand: was archived).
    pub(super) fn check_card(&self) -> Flow<Value> {
        let card = self.t.board.task(&self.task_id)?;
        let archived = !card["archived_at"].is_null();
        if self.mode.on_demand() {
            if archived {
                self.say("review: card was archived, stopping");
                return Err(Stop::Exit(0));
            }
            return Ok(card);
        }
        if text(&card, "status") != "testing" || archived {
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

    /// Move the card to Blocked; on demand, only comment: those runs never move it.
    pub(super) fn block(&self, reason: &str) {
        if self.mode.on_demand() {
            self.say(reason);
            return;
        }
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

    pub(super) fn loop_(&mut self) -> Flow<()> {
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
            let at_merge = std::mem::take(&mut self.merge_conflict);
            if at_merge || pr.mergeable == "CONFLICTING" {
                let base = &pr.base_ref_name;
                self.fix_round(
                    Budget::Merge,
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
                    Budget::Code,
                    &format!("CI is failing on this PR. Fix the failures below.\n\n{failures}"),
                    &failures,
                )?;
                continue;
            }
            let reviewed = self.head_sha()?;
            if self.unchanged_since_review(&pr.base_ref_name) {
                if self.merge(&reviewed)? {
                    return Ok(());
                }
                continue;
            }
            self.reviews += 1;
            let rereview = self.rereview.take();
            let prompt = self.review_prompt(pr.number, rereview.as_ref(), &reviewed);
            let out = Self::claude_result(self.t.claude.review(
                self.wt(),
                &prompt,
                &self.run_dir,
                self.reviews,
            ))?;
            self.record_usage("review", self.reviews, &out);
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
                self.rereview = Some(Rereview {
                    sha: reviewed,
                    findings: listed.clone(),
                    count: must_fix.len(),
                });
                self.fix_round(
                    Budget::Code,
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

    /// Run to the end and return the exit code. The checkout is always removed.
    pub fn run(&mut self) -> i32 {
        tracing::info!("review: {} run started", self.mode.as_str());
        let end = self
            .needs_brief()
            .and_then(|()| self.start())
            .and_then(|()| self.body())
            .map_err(|stop| match stop {
                Stop::Crash(e) if is_network_error(&e) => {
                    Stop::Block(format!("{NETWORK_BLOCK}: {e}"))
                }
                other => other,
            });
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
        tracing::info!("review: run ended (exit {code})");
        code
    }
}

#[cfg(test)]
#[path = "fix_tests.rs"]
mod fix_tests;
#[cfg(test)]
#[path = "network_tests.rs"]
mod network_tests;
#[cfg(test)]
#[path = "flow_tests.rs"]
mod tests;
