//! The review job queue (docs/BEHAVIOR.md, A.2.2): one job per card, FIFO, at most
//! `max_reviewers` running, at most [`REVIEW_MAX_RUNS`] runs per card, exit 75 not counted.
//!
//! The `command_jobs` and `command_runs` tables are the truth: every decision is one
//! transaction, so a restarted server finds the queue as it was. Memory only holds what the
//! tables cannot: the handles of the children this process started (their exit codes) and
//! the last finished jobs. A job started before a restart is followed by pid and process
//! start time (`ps -o lstart=`), so a reused pid is never mistaken for the review.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Value, json};

pub(super) use super::job_env::reviewer_of;
use super::job_env::{provider_env, stored_settings};
use super::{Mode, REVIEW_KEY, REVIEW_MAX_RUNS, REVIEW_RULE, ReviewConfig};
use crate::domain::provider::Provider;
use crate::domain::time::now_iso;
use crate::ext::Cmd;
use crate::ext::cmd::{CmdSpec, Detached};
use crate::live::ws::Hub;
use crate::load::LoadGate;
use crate::store::command_ops::{self, JobRow};
use crate::store::{Result, Store, settings, task_ops};
use crate::usage::UsageGate;

/// How many finished jobs are remembered.
const HISTORY_KEPT: usize = 20;
/// Actor of the move to Blocked when the run budget is spent.
const QUEUE_ACTOR: &str = "automation";
const PS_TIMEOUT: Duration = Duration::from_secs(5);

/// What `submit` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Submitted {
    Started,
    /// Its start was due but the process could not be spawned: the job ended at once,
    /// without counting the run.
    SpawnFailed,
    Queued,
    AlreadyRunning,
    AlreadyQueued,
    /// The card already ran this many times: it was moved to Blocked instead.
    MaxRuns(i64),
}

/// A finished job, as the status keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub ts: String,
    pub task_id: String,
    pub pid: Option<i64>,
    pub rc: Option<i32>,
}

pub struct ReviewService {
    pub(super) store: Store,
    pub(super) cmd: Arc<dyn Cmd>,
    pub(super) hub: Hub,
    pub cfg: ReviewConfig,
    pub(super) att_dir: PathBuf,
    /// No queued review starts while the machine is overloaded (`crate::load`).
    load: Arc<LoadGate>,
    /// Nor while the Claude usage is over a limit (`crate::usage`).
    usage: Arc<UsageGate>,
    /// Serialises the decisions of one process: submit, start, finish, drain.
    pub(super) gate: Mutex<()>,
    /// The children this process started, by card.
    pub(super) live: Mutex<HashMap<String, Arc<Detached>>>,
    finished: Mutex<VecDeque<Finished>>,
}

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl ReviewService {
    pub fn new(
        store: Store,
        cmd: Arc<dyn Cmd>,
        hub: Hub,
        cfg: ReviewConfig,
        att_dir: PathBuf,
        load: Arc<LoadGate>,
        usage: Arc<UsageGate>,
    ) -> Arc<Self> {
        Arc::new(ReviewService {
            store,
            cmd,
            hub,
            cfg,
            att_dir,
            load,
            usage,
            gate: Mutex::new(()),
            live: Mutex::default(),
            finished: Mutex::default(),
        })
    }

    pub(super) fn publish_jobs(&self, task_id: &str) {
        self.hub.publish(json!({"type": "jobs", "id": task_id}));
    }

    /// Queue or start a review of `task_id`.
    pub fn submit(
        &self,
        task_id: &str,
        project_id: &str,
        title: &str,
        mode: Mode,
    ) -> Result<Submitted> {
        self.submit_with(task_id, project_id, title, mode, false)
    }

    /// [`submit`](Self::submit); with `fresh_budget` (a person's "try again") the card's run
    /// budget starts over first when no job of it is queued or running, as when a person
    /// moves it out of Blocked, so it never ends in [`Submitted::MaxRuns`].
    pub(crate) fn submit_with(
        &self,
        task_id: &str,
        project_id: &str,
        title: &str,
        mode: Mode,
        fresh_budget: bool,
    ) -> Result<Submitted> {
        self.submit_with_reviewer(task_id, project_id, title, mode, fresh_budget, None)
    }

    /// [`submit_with`](Self::submit_with) with the reviewer chosen for this run; `None`
    /// follows the `review_provider` setting when the job starts.
    pub(crate) fn submit_with_reviewer(
        &self,
        task_id: &str,
        project_id: &str,
        title: &str,
        mode: Mode,
        fresh_budget: bool,
        reviewer: Option<Provider>,
    ) -> Result<Submitted> {
        let _gate = lock(&self.gate);
        let mut ctx = json!({
            "task_id": task_id, "mode": mode.as_str(), "project_id": project_id, "title": title
        });
        if let Some(p) = reviewer {
            ctx["reviewer"] = json!(p.as_str());
        }
        let ctx = ctx.to_string();
        let outcome = self.store.write(|tx| {
            if let Some(job) = command_ops::get_job(tx, REVIEW_KEY, task_id)? {
                return Ok(if job.running {
                    Submitted::AlreadyRunning
                } else {
                    Submitted::AlreadyQueued
                });
            }
            if fresh_budget {
                command_ops::reset_runs(tx, REVIEW_KEY, task_id)?;
            }
            let runs = command_ops::runs(tx, REVIEW_KEY, task_id)?;
            if runs >= REVIEW_MAX_RUNS {
                let note = format!(
                    "'{REVIEW_RULE}' already ran {runs} times for this task \
(max_runs={REVIEW_MAX_RUNS}); not launching again. To allow new runs, a person or an \
interactive session must move the card out of Blocked, or a person must click Review & merge."
                );
                task_ops::move_to(tx, task_id, "blocked", QUEUE_ACTOR, Some(&note), None, None)?;
                return Ok(Submitted::MaxRuns(runs));
            }
            let s = settings::current(tx)?;
            let running = command_ops::list_jobs(tx, REVIEW_KEY)?
                .iter()
                .filter(|j| j.running)
                .count() as i64;
            // The load is read only when the review would start now.
            if s.automation_paused
                || running >= s.max_reviewers
                || self.load.check(&s).is_some()
                || self.usage.hold(&s).is_some()
                || self.usage.full(&s, crate::usage::running_agents(tx)?)
            {
                command_ops::insert_queued(tx, REVIEW_KEY, task_id, REVIEW_RULE, &ctx)?;
                Ok(Submitted::Queued)
            } else {
                command_ops::insert_running(tx, REVIEW_KEY, task_id, REVIEW_RULE, &ctx)?;
                command_ops::bump_runs(tx, REVIEW_KEY, task_id, 1)?;
                Ok(Submitted::Started)
            }
        })?;
        let outcome = match outcome {
            Submitted::Started if !self.spawn(task_id, mode, reviewer) => Submitted::SpawnFailed,
            other => other,
        };
        match &outcome {
            Submitted::Queued => tracing::info!("review: {task_id}: queued ({})", mode.as_str()),
            Submitted::MaxRuns(runs) => {
                tracing::warn!("review: {task_id}: not started, already ran {runs} times; blocked")
            }
            _ => {}
        }
        self.publish_jobs(task_id);
        Ok(outcome)
    }

    /// Start `kanbot review <card> <mode>` in its own session and record its process. A
    /// spawn failure finishes the job without counting the run; `false` then.
    fn spawn(&self, task_id: &str, mode: Mode, reviewer: Option<Provider>) -> bool {
        let log = self.cfg.log_dir.join("review.log");
        let mut spec = CmdSpec::new(&self.cfg.exe)
            .args(["review", task_id, mode.as_str()])
            .env("KANBAN_URL", &self.cfg.board_url);
        spec = provider_env(spec, stored_settings(&self.store), reviewer);
        if self.cfg.lang_fallback {
            spec = spec.env("LANG", "en_US.UTF-8");
        }
        match self.cmd.spawn_detached(&spec, &log) {
            Ok(handle) => {
                let pid = handle.pid;
                let started = self.proc_start(pid);
                let saved = self.store.write(|tx| {
                    command_ops::set_process(
                        tx,
                        REVIEW_KEY,
                        task_id,
                        i64::from(pid),
                        started.as_deref(),
                    )
                });
                if let Err(e) = saved {
                    tracing::warn!("review: could not record the process of {task_id}: {e}");
                }
                tracing::info!("review: {task_id}: started ({}, pid {pid})", mode.as_str());
                lock(&self.live).insert(task_id.to_string(), Arc::new(handle));
                true
            }
            Err(e) => {
                tracing::warn!("review: could not start the job for {task_id}: {e}");
                self.finish(task_id, None, true);
                false
            }
        }
    }

    /// `ps -o lstart= -p <pid>`: when the process started, as text. With the pid it
    /// identifies the process across restarts.
    fn proc_start(&self, pid: u32) -> Option<String> {
        let spec = CmdSpec::new("ps")
            .args(["-o", "lstart=", "-p", &pid.to_string()])
            .timeout(PS_TIMEOUT);
        let out = self.cmd.run(&spec).ok().filter(|o| o.success())?;
        let text = out.stdout.trim().to_string();
        (!text.is_empty()).then_some(text)
    }

    /// The process `pid` started at `proc_start` is still there.
    pub(super) fn same_process(&self, pid: Option<i64>, proc_start: Option<&str>) -> bool {
        let (Some(pid), Some(want)) = (pid.and_then(|p| u32::try_from(p).ok()), proc_start) else {
            return false;
        };
        self.proc_start(pid).as_deref() == Some(want)
    }

    /// A job ended. An exit code of 75 (try again later) or a failed spawn does not count
    /// as a run. The code and the reviewer chosen for the run are kept; the row goes away.
    pub(super) fn finish(&self, task_id: &str, rc: Option<i32>, spawn_failed: bool) {
        let pid = self
            .store
            .write(|tx| {
                let job = command_ops::get_job(tx, REVIEW_KEY, task_id)?;
                let pid = job.as_ref().and_then(|j| j.pid);
                let reviewer = job.as_ref().and_then(reviewer_of);
                if rc == Some(super::flow::EXIT_RETRY_LATER) || spawn_failed {
                    command_ops::bump_runs(tx, REVIEW_KEY, task_id, -1)?;
                }
                command_ops::set_rc(tx, REVIEW_KEY, task_id, rc)?;
                // The A.2.8 retries run after the row is gone: they reuse it and the end.
                let reviewer = reviewer.map(Provider::as_str);
                command_ops::set_reviewer(tx, REVIEW_KEY, task_id, reviewer)?;
                self.note_run_end(tx, task_id, job.as_ref(), rc)?;
                command_ops::delete_job(tx, REVIEW_KEY, task_id)?;
                Ok(pid)
            })
            .unwrap_or_else(|e| {
                tracing::warn!("review: could not finish the job of {task_id}: {e}");
                None
            });
        lock(&self.live).remove(task_id);
        match rc {
            Some(0) => tracing::info!("review: {task_id}: finished (exit 0)"),
            Some(super::flow::EXIT_RETRY_LATER) => {
                tracing::info!("review: {task_id}: finished, try again later (exit 75)")
            }
            Some(c) => tracing::warn!("review: {task_id}: finished (exit {c})"),
            None if spawn_failed => {}
            None => tracing::warn!("review: {task_id}: finished (no exit code)"),
        }
        let mut done = lock(&self.finished);
        done.push_front(Finished {
            ts: now_iso(),
            task_id: task_id.to_string(),
            pid,
            rc,
        });
        done.truncate(HISTORY_KEPT);
        drop(done);
        self.publish_jobs(task_id);
    }

    /// Start queued jobs, oldest first, while there are free reviewer slots, automation
    /// is not paused, the machine is not overloaded (`crate::load`) and the Claude usage is under
    /// its limits (`crate::usage`).
    pub(super) fn drain_locked(&self) {
        loop {
            let next = self.store.write(|tx| {
                let s = settings::current(tx)?;
                if s.automation_paused {
                    return Ok(None);
                }
                let jobs = command_ops::list_jobs(tx, REVIEW_KEY)?;
                let running = jobs.iter().filter(|j| j.running).count() as i64;
                let Some(job) = jobs.into_iter().find(|j| !j.running) else {
                    return Ok(None);
                };
                if running >= s.max_reviewers
                    || self.load.check(&s).is_some()
                    || self.usage.hold(&s).is_some()
                    || self.usage.full(&s, crate::usage::running_agents(tx)?)
                {
                    return Ok(None);
                }
                command_ops::mark_running(tx, REVIEW_KEY, &job.task_id)?;
                command_ops::bump_runs(tx, REVIEW_KEY, &job.task_id, 1)?;
                Ok(Some(job))
            });
            let job = match next {
                Ok(Some(job)) => job,
                Ok(None) => return,
                Err(e) => {
                    tracing::warn!("review: could not drain the queue: {e}");
                    return;
                }
            };
            match mode_of(&job) {
                Some(mode) => {
                    self.spawn(&job.task_id, mode, reviewer_of(&job));
                }
                None => {
                    tracing::warn!("review: dropping the job of {}: no mode", job.task_id);
                    self.finish(&job.task_id, None, true);
                }
            }
            self.publish_jobs(&job.task_id);
        }
    }

    /// `max_reviewers` changed (it is already stored): start what now fits.
    pub fn apply_limit(&self) {
        let _gate = lock(&self.gate);
        self.drain_locked();
    }

    /// One look at the running jobs: finish the ones that ended, then drain the queue.
    pub fn tick(&self) {
        let _gate = lock(&self.gate);
        let rows = self
            .store
            .read(|c| command_ops::list_jobs(c, REVIEW_KEY))
            .unwrap_or_default();
        for row in rows.iter().filter(|r| r.running) {
            let handle = lock(&self.live).get(&row.task_id).cloned();
            match handle {
                Some(h) => {
                    if let Some(code) = h.poll() {
                        self.finish(&row.task_id, code, false);
                    }
                }
                None if !self.same_process(row.pid, row.proc_start.as_deref()) => {
                    self.finish(&row.task_id, None, false);
                }
                None => {}
            }
        }
        self.drain_locked();
    }

    /// The queue as `commands` reports it: running, queued and the last finished jobs.
    pub fn status(&self) -> Value {
        let rows = self
            .store
            .read(|c| command_ops::list_jobs(c, REVIEW_KEY))
            .unwrap_or_default();
        let running: Vec<Value> = rows
            .iter()
            .filter(|r| r.running)
            .map(|r| json!({"rule": r.rule_name, "task_id": r.task_id, "pid": r.pid, "started_at": r.started_at}))
            .collect();
        let queued: Vec<Value> = rows
            .iter()
            .filter(|r| !r.running)
            .map(|r| json!({"rule": r.rule_name, "task_id": r.task_id, "queued_at": r.queued_at}))
            .collect();
        let finished: Vec<Value> = lock(&self.finished)
            .iter()
            .map(|f| json!({"ts": f.ts, "rule": REVIEW_RULE, "task_id": f.task_id, "pid": f.pid, "rc": f.rc}))
            .collect();
        json!({"running": running, "queued": queued, "orphaned": [], "finished": finished})
    }
}

/// The mode a job was submitted with, from its `ctx`.
fn mode_of(job: &JobRow) -> Option<Mode> {
    let ctx: Value = serde_json::from_str(&job.ctx).ok()?;
    Mode::parse(ctx.get("mode")?.as_str()?)
}

#[cfg(test)]
#[path = "queue_load_tests.rs"]
mod load_tests;
#[cfg(test)]
#[path = "queue_reviewer_tests.rs"]
mod reviewer_tests;
#[cfg(test)]
#[path = "queue_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "queue_usage_tests.rs"]
mod usage_tests;
