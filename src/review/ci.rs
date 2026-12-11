//! Waiting for CI in the review runner (docs/BEHAVIOR.md, A.2.3, `_wait_ci`). A failing
//! job that never got a runner is a GitHub outage, not a code failure: it is re-run, at
//! most [`MAX_RUNNER_RERUNS`] times per run, and never handed to a fix round. A job still
//! queued with no runner after [`QUEUED_NO_RUNNER_SEC`] is the same outage: it is
//! cancelled and re-run on that budget (T-557), unless other jobs of the repo run on its
//! runner OS: then it only waits on the account's concurrency limit (T-566).

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::flow::{CI_DEADLINE_SEC, EXIT_RETRY_LATER, Flow, POLL_SEC, RERUN_GRACE_SEC, Run, Stop};
use crate::domain::ci::{actions_job, ci_state_buckets, failing, never_ran, queued_no_runner};
use crate::domain::runner::{is_running, same_runner};

const FAILURE_TEXT_CHARS: usize = 3000;
/// Re-runs of CI jobs that never got a runner, per review run.
pub const MAX_RUNNER_RERUNS: u32 = 2;
/// The start of the Block reason once those re-runs are spent (a transient block, A.2.8).
pub const NO_RUNNER_BLOCK: &str = "review: CI never got a GitHub runner (runner outage)";
/// After the run's own push, how long a PR that never had checks still waits for them to
/// register before `none` is final (T-518).
pub const NO_CHECKS_GRACE_SEC: f64 = 120.0;
/// How long every pending check must have been queued with no runner before the run takes
/// it as a runner outage and cancels it to re-run it (T-557).
pub const QUEUED_NO_RUNNER_SEC: f64 = 600.0;
/// The card comment when GitHub kept refusing the re-run of a run the review cancelled.
const RERUN_REFUSED: &str = "review: GitHub refused to re-run the cancelled CI run for 30 min, click Review & merge to retry";

/// Checks that never got a runner: their names and the runs to re-run (or cancel).
#[derive(Default)]
struct NeverRan {
    names: Vec<String>,
    runs: Vec<i64>,
}

impl NeverRan {
    fn add(&mut self, check: &Value, run: i64) {
        let name = check.get("name").and_then(Value::as_str).unwrap_or("?");
        self.names.push(name.to_string());
        if !self.runs.contains(&run) {
            self.runs.push(run);
        }
    }
}

/// What one CI wait knows of its pending checks (T-557).
#[derive(Default)]
struct Queued {
    /// When each pending check (by link) was first seen pending.
    since: HashMap<String, f64>,
    /// Pending checks whose job has a runner: waited on, never read again.
    running: HashSet<String>,
    /// Runs this wait cancelled: their re-run was already counted. A run leaves once its
    /// re-run went through (T-566).
    cancelled: Vec<i64>,
    /// Cancelled runs whose re-run GitHub refused: they stay in `cancelled` while CI fails,
    /// and leave it once CI does not (T-586).
    refused: Vec<i64>,
    /// When this wait last cancelled runs: a refused re-run gives up 30 min later (T-613).
    cancelled_at: f64,
    /// Failed reads of the queued jobs in a row, and no new read before `read_after`: the
    /// wait backs off from [`POLL_SEC`] to [`QUEUED_NO_RUNNER_SEC`] (T-613).
    read_fails: u32,
    read_after: f64,
}

impl Queued {
    /// A read of the queued jobs failed: wait twice as long as last time before the next.
    fn read_failed(&mut self, now: f64) {
        let wait = POLL_SEC * 2f64.powi(self.read_fails.min(16) as i32);
        self.read_fails += 1;
        self.read_after = now + wait.min(QUEUED_NO_RUNNER_SEC);
    }
}

/// Whether the other jobs of a repo run on the runner OS of the queued jobs (T-566).
#[derive(PartialEq, Eq)]
enum Idle {
    Yes,
    /// Other jobs run on that runner OS: the queued ones wait on the concurrency limit.
    Busy,
    /// The running jobs could not be read: asked again after a back-off (T-586, T-613).
    Unknown,
}

fn link(check: &Value) -> &str {
    check.get("link").and_then(Value::as_str).unwrap_or("")
}

impl Run<'_> {
    /// Poll until CI is `success`, `none` or a `failure` that survived one rerun. A head
    /// that moved is fetched and the wait goes on. No checks within
    /// [`NO_CHECKS_GRACE_SEC`] of the run's own push still counts as pending, since GitHub
    /// may not have registered that push's checks yet. Pending past 30 minutes ends the run
    /// with exit 75. Failing jobs that never got a runner are re-run instead, each re-run
    /// restarting those 30 minutes, and block once [`MAX_RUNNER_RERUNS`] are spent. A PR
    /// that conflicts while CI is pending or none returns `conflict` at once: GitHub runs
    /// no checks on it, so the caller takes the merge round (T-565).
    pub(super) fn wait_ci(&mut self) -> Flow<(&'static str, Vec<Value>)> {
        let mut deadline = self.t.clock.now() + CI_DEADLINE_SEC;
        let mut grace_until: Option<f64> = None;
        let mut queued = Queued::default();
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
                if matches!(state, "pending" | "none") && pr.mergeable == "CONFLICTING" {
                    // GitHub runs no checks on a conflicting PR: the conflict step (T-565).
                    self.log("review: the PR conflicts with its base while CI is awaited");
                    return Ok(("conflict", checks));
                }
            }
            if state != "failure" && !queued.refused.is_empty() {
                // CI left failure: a refused run is no longer its own cancel (T-586).
                let refused = std::mem::take(&mut queued.refused);
                queued.cancelled.retain(|r| !refused.contains(r));
            }
            if state == "failure" {
                if grace_until.is_some_and(|g| self.t.clock.now() < g) {
                    self.t.clock.sleep(POLL_SEC);
                    continue;
                }
                if let Some(never) = self.never_ran(&checks) {
                    if !queued.cancelled.is_empty()
                        && never.runs.iter().all(|r| queued.cancelled.contains(r))
                    {
                        // Its own cancel: that re-run was counted then. A refused re-run
                        // (the run is still finishing) is tried again at the next poll.
                        let refused = self.rerun_runs(&never.runs);
                        let now = self.t.clock.now();
                        if refused.len() < never.runs.len() {
                            // The accepted re-runs get the grace of a re-run (T-586).
                            grace_until = Some(now + RERUN_GRACE_SEC);
                            deadline = now + CI_DEADLINE_SEC;
                        }
                        queued
                            .cancelled
                            .retain(|r| !never.runs.contains(r) || refused.contains(r));
                        queued.refused = refused.clone();
                        if !refused.is_empty() {
                            // Timed from the cancel: an accepted re-run moves `deadline`.
                            if now >= queued.cancelled_at + CI_DEADLINE_SEC {
                                self.say(RERUN_REFUSED);
                                return Err(Stop::Exit(EXIT_RETRY_LATER));
                            }
                            self.t.clock.sleep(POLL_SEC);
                            continue;
                        }
                    } else {
                        self.rerun_never_ran(&never)?;
                    }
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
            if state == "pending" && self.cancel_queued(&mut queued, &checks)? {
                deadline = self.t.clock.now() + CI_DEADLINE_SEC;
            } else if self.t.clock.now() >= deadline {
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
        let mut never = NeverRan::default();
        for check in failing(checks) {
            let (run, job) = actions_job(link(check))?;
            match self.t.gh.job(&self.url, job) {
                Ok(j) if never_ran(&j) => {}
                Ok(_) => return None,
                Err(e) => {
                    self.log(&format!("could not read CI job {job}: {e}"));
                    return None;
                }
            }
            never.add(check, run);
        }
        (!never.names.is_empty()).then_some(never)
    }

    /// With CI pending: when every pending check is an Actions job queued with no runner
    /// for [`QUEUED_NO_RUNNER_SEC`] (the other checks are done, or CI would be failing),
    /// cancel its runs to re-run them, on the [`MAX_RUNNER_RERUNS`] budget, and return true;
    /// Block once that budget is spent. A job with a runner is waited on as usual, and so is
    /// a job queued while other jobs run on its runner OS (T-566).
    fn cancel_queued(&mut self, q: &mut Queued, checks: &[Value]) -> Flow<bool> {
        let now = self.t.clock.now();
        let pending: Vec<&Value> = checks
            .iter()
            .filter(|c| c.get("bucket").and_then(Value::as_str) == Some("pending"))
            .collect();
        q.since.retain(|l, _| pending.iter().any(|c| link(c) == l));
        for check in &pending {
            q.since.entry(link(check).to_string()).or_insert(now);
        }
        let waited = |c: &&Value| q.since[link(c)] + QUEUED_NO_RUNNER_SEC <= now;
        if pending.is_empty()
            || !pending.iter().all(waited)
            || pending.iter().any(|c| q.running.contains(link(c)))
            || now < q.read_after
        {
            return Ok(false);
        }
        let mut stuck = NeverRan::default();
        let mut stuck_jobs = Vec::new();
        for check in &pending {
            let Some((run, job)) = actions_job(link(check)) else {
                return Ok(false);
            };
            match self.t.gh.job(&self.url, job) {
                Ok(j) if queued_no_runner(&j) => {
                    stuck.add(check, run);
                    stuck_jobs.push(j);
                }
                Ok(j) => {
                    if !never_ran(&j) {
                        q.running.insert(link(check).to_string());
                    }
                    q.read_fails = 0;
                    return Ok(false);
                }
                Err(e) => {
                    self.log(&format!("could not read CI job {job}: {e}"));
                    q.read_failed(now);
                    return Ok(false);
                }
            }
        }
        let names = stuck.names.join(", ");
        let idle = self.runners_idle(&stuck_jobs, &names);
        if idle == Idle::Unknown {
            // Keeps the wait's start: a failed read costs a back-off, not the 10 min (T-586).
            q.read_failed(now);
            return Ok(false);
        }
        q.read_fails = 0;
        if idle == Idle::Busy {
            for check in &pending {
                q.since.insert(link(check).to_string(), now);
            }
            return Ok(false);
        }
        if self.runner_reruns >= MAX_RUNNER_RERUNS {
            return Err(Stop::Block(format!(
                "{NO_RUNNER_BLOCK} after {MAX_RUNNER_RERUNS} re-runs: {names}"
            )));
        }
        self.runner_reruns += 1;
        for run in &stuck.runs {
            if let Err(e) = self.t.gh.cancel_run(&self.url, *run) {
                self.log(&format!("could not cancel CI run {run}: {e}"));
            }
            q.cancelled.push(*run);
        }
        q.cancelled_at = now;
        for check in &pending {
            q.since.insert(link(check).to_string(), now);
        }
        let it = if stuck.names.len() == 1 { "it" } else { "them" };
        self.say(&format!(
            "review: {names} waited over {} min in the queue with no GitHub runner, cancelling \
and re-running {it} ({} of {MAX_RUNNER_RERUNS})",
            (QUEUED_NO_RUNNER_SEC / 60.0) as u32,
            self.runner_reruns
        ));
        Ok(true)
    }

    /// Whether no other job of the repo runs on the runner OS of these queued jobs (T-566):
    /// `Yes` lets the caller cancel them; `Busy` means they wait on the account's
    /// concurrency limit, not on an outage, and their 600 s restart; `Unknown` (the list
    /// could not be read) cancels nothing and keeps their 600 s, so the read is tried again
    /// after a back-off (T-586, T-613).
    fn runners_idle(&self, stuck: &[Value], names: &str) -> Idle {
        let jobs = match self.t.gh.in_progress_jobs(&self.url) {
            Ok(jobs) => jobs,
            Err(e) => {
                self.log(&format!("could not read the running CI jobs: {e}"));
                return Idle::Unknown;
            }
        };
        let busy = stuck.iter().any(|s| {
            jobs.iter()
                .any(|j| is_running(j) && j.get("id") != s.get("id") && same_runner(s, j))
        });
        if busy {
            self.log(&format!(
                "review: {names} queued behind other running jobs of its runner OS \
(concurrency limit), waiting"
            ));
            return Idle::Busy;
        }
        Idle::Yes
    }

    /// `gh run rerun <run> --failed` for each run; a refusal is logged. The refused runs.
    fn rerun_runs(&self, runs: &[i64]) -> Vec<i64> {
        let mut refused = Vec::new();
        for run in runs {
            if let Err(e) = self.t.gh.rerun_run(&self.url, *run) {
                self.log(&format!("could not re-run CI run {run}: {e}"));
                refused.push(*run);
            }
        }
        refused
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
        self.rerun_runs(&never.runs);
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

#[cfg(test)]
#[path = "ci_queued_tests.rs"]
mod queued_tests;
