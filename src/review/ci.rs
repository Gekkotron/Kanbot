//! Waiting for CI in the review runner (docs/BEHAVIOR.md, A.2.3, `_wait_ci`). A failing
//! job that never got a runner is a GitHub outage, not a code failure: it is re-run, at
//! most [`MAX_RUNNER_RERUNS`] times per run, and never handed to a fix round.

use serde_json::Value;

use super::flow::{CI_DEADLINE_SEC, EXIT_RETRY_LATER, Flow, POLL_SEC, RERUN_GRACE_SEC, Run, Stop};
use crate::domain::ci::{actions_job, ci_state_buckets, failing, never_ran};

const FAILURE_TEXT_CHARS: usize = 3000;
/// Re-runs of CI jobs that never got a runner, per review run.
pub const MAX_RUNNER_RERUNS: u32 = 2;
/// The start of the Block reason once those re-runs are spent (a transient block, A.2.8).
pub const NO_RUNNER_BLOCK: &str = "review: CI never got a GitHub runner (runner outage)";
/// After the run's own push, how long a PR that never had checks still waits for them to
/// register before `none` is final (T-518).
pub const NO_CHECKS_GRACE_SEC: f64 = 120.0;

/// Failing checks that never got a runner: their names and the runs to re-run.
struct NeverRan {
    names: Vec<String>,
    runs: Vec<i64>,
}

impl Run<'_> {
    /// Poll until CI is `success`, `none` or a `failure` that survived one rerun. A head
    /// that moved is fetched and the wait goes on. No checks within
    /// [`NO_CHECKS_GRACE_SEC`] of the run's own push still counts as pending, since GitHub
    /// may not have registered that push's checks yet. Pending past 30 minutes ends the run
    /// with exit 75. Failing jobs that never got a runner are re-run instead, each re-run
    /// restarting those 30 minutes, and block once [`MAX_RUNNER_RERUNS`] are spent.
    pub(super) fn wait_ci(&mut self) -> Flow<(&'static str, Vec<Value>)> {
        let mut deadline = self.t.clock.now() + CI_DEADLINE_SEC;
        let mut grace_until: Option<f64> = None;
        loop {
            self.check_deadline()?;
            let pr = self.fresh_pr()?;
            let sha = self.head_sha()?;
            let (mut state, checks) = if pr.head_ref_oid != sha {
                self.refresh()?;
                ("pending", Vec::new())
            } else {
                let checks = self.t.gh.checks(&self.url)?;
                (ci_state_buckets(&checks), checks)
            };
            if pr.head_ref_oid == sha {
                if !checks.is_empty() {
                    self.had_checks = true;
                } else if self.had_checks || self.in_push_grace() {
                    // Checks not registered yet after a push.
                    state = "pending";
                }
            }
            if state == "failure" {
                if grace_until.is_some_and(|g| self.t.clock.now() < g) {
                    self.t.clock.sleep(POLL_SEC);
                    continue;
                }
                if let Some(never) = self.never_ran(&checks) {
                    self.rerun_never_ran(&never)?;
                    let now = self.t.clock.now();
                    grace_until = Some(now + RERUN_GRACE_SEC);
                    deadline = now + CI_DEADLINE_SEC;
                    self.t.clock.sleep(POLL_SEC);
                    continue;
                }
                if self.reran.insert(sha) {
                    self.t.gh.rerun_failed(&self.url)?;
                    grace_until = Some(self.t.clock.now() + RERUN_GRACE_SEC);
                    self.t.clock.sleep(POLL_SEC);
                    continue;
                }
                return Ok(("failure", checks));
            }
            if state == "success" || state == "none" {
                return Ok((state, checks));
            }
            if self.t.clock.now() >= deadline {
                self.say("review: CI still pending after 30 min, click Review & merge to retry");
                return Err(Stop::Exit(EXIT_RETRY_LATER));
            }
            self.t.clock.sleep(POLL_SEC);
        }
    }

    /// Whether the run pushed less than [`NO_CHECKS_GRACE_SEC`] ago.
    fn in_push_grace(&self) -> bool {
        self.pushed_at
            .is_some_and(|t| self.t.clock.now() < t + NO_CHECKS_GRACE_SEC)
    }

    /// `Some` when every failing check is an Actions job with no runner and no steps. A
    /// check of another CI, or a job that cannot be read, is a real failure.
    fn never_ran(&self, checks: &[Value]) -> Option<NeverRan> {
        let mut never = NeverRan {
            names: Vec::new(),
            runs: Vec::new(),
        };
        for check in failing(checks) {
            let link = check.get("link").and_then(Value::as_str).unwrap_or("");
            let (run, job) = actions_job(link)?;
            match self.t.gh.job(&self.url, job) {
                Ok(j) if never_ran(&j) => {}
                Ok(_) => return None,
                Err(e) => {
                    self.log(&format!("could not read CI job {job}: {e}"));
                    return None;
                }
            }
            let name = check.get("name").and_then(Value::as_str).unwrap_or("?");
            never.names.push(name.to_string());
            if !never.runs.contains(&run) {
                never.runs.push(run);
            }
        }
        (!never.names.is_empty()).then_some(never)
    }

    /// Re-run the runs of jobs that never got a runner, with a card comment; Block once
    /// [`MAX_RUNNER_RERUNS`] are spent.
    fn rerun_never_ran(&mut self, never: &NeverRan) -> Flow<()> {
        let names = never.names.join(", ");
        if self.runner_reruns >= MAX_RUNNER_RERUNS {
            return Err(Stop::Block(format!(
                "{NO_RUNNER_BLOCK} after {MAX_RUNNER_RERUNS} re-runs: {names}"
            )));
        }
        self.runner_reruns += 1;
        for run in &never.runs {
            if let Err(e) = self.t.gh.rerun_run(&self.url, *run) {
                self.log(&format!("could not re-run CI run {run}: {e}"));
            }
        }
        let it = if never.names.len() == 1 { "it" } else { "them" };
        self.say(&format!(
            "review: {names} never got a GitHub runner (no steps ran), re-running {it} ({} of \
{MAX_RUNNER_RERUNS})",
            self.runner_reruns
        ));
        Ok(())
    }

    /// The brief of a CI fix round: the failing checks and the end of their logs.
    pub(super) fn ci_failure_text(&self, checks: &[Value]) -> String {
        let names: Vec<&str> = failing(checks)
            .map(|c| c.get("name").and_then(Value::as_str).unwrap_or("?"))
            .collect();
        let logs = self.t.gh.failed_logs(&self.url).unwrap_or_else(|e| {
            self.log(&format!("could not fetch failed logs: {e}"));
            String::new()
        });
        format!("Failing checks: {}\n{logs}", names.join(", "))
            .chars()
            .take(FAILURE_TEXT_CHARS)
            .collect()
    }
}

#[cfg(test)]
#[path = "ci_tests.rs"]
mod tests;
