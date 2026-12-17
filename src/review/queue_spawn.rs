//! Starting a review job's process and following it by pid and process start time
//! (docs/BEHAVIOR.md, A.2.2).

use std::sync::Arc;

use chrono::Utc;

use super::{PS_TIMEOUT, ReviewService, lock};
use crate::domain::provider::Provider;
use crate::domain::time::parse_iso;
use crate::ext::cmd::CmdSpec;
use crate::review::flow::RUN_DEADLINE_SEC;
use crate::review::job_env::{provider_env, stored_settings};
use crate::review::{Mode, REVIEW_KEY};
use crate::store::command_ops::{self, JobRow};
use crate::store::projects;

impl ReviewService {
    /// Start `kanbot review <card> <mode>` in its own session and record its process. A
    /// spawn failure finishes the job without counting the run; `false` then.
    pub(super) fn spawn(&self, task_id: &str, mode: Mode, reviewer: Option<Provider>) -> bool {
        let log = self.cfg.log_dir.join("review.log");
        let mut spec = CmdSpec::new(&self.cfg.exe)
            .args(["review", task_id, mode.as_str()])
            .env("KANBAN_URL", &self.cfg.board_url);
        // The card's project may push and review as its own GitHub account (B.1.9): the run
        // reads `KANBAN_GH_USER`, so it gets that one instead of the board's.
        match self.store.read(|c| projects::gh_user_of_task(c, task_id)) {
            Ok(Some(user)) => spec = spec.env("KANBAN_GH_USER", user),
            Ok(None) => {}
            Err(e) => tracing::warn!("review: GitHub account of {task_id} unreadable: {e}"),
        }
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
    pub(in crate::review) fn same_process(
        &self,
        pid: Option<i64>,
        proc_start: Option<&str>,
    ) -> bool {
        let (Some(pid), Some(want)) = (pid.and_then(|p| u32::try_from(p).ok()), proc_start) else {
            return false;
        };
        self.proc_start(pid).as_deref() == Some(want)
    }

    /// What `ps` says about the process `pid` started at `proc_start`. A `ps` that could not
    /// run (fork failure), timed out, or failed in another way gives [`Liveness::Unknown`],
    /// not [`Liveness::Gone`]: under load that misread must not pass a live runner for dead.
    /// With no start time recorded (its `ps` failed at spawn), a pid that runs cannot be told
    /// from a reused one: [`Liveness::Unknown`] too; no such pid is [`Liveness::Gone`].
    fn liveness(&self, pid: Option<i64>, proc_start: Option<&str>) -> Liveness {
        let Some(pid) = pid.and_then(|p| u32::try_from(p).ok()) else {
            return Liveness::Gone;
        };
        let spec = CmdSpec::new("ps")
            .args(["-o", "lstart=", "-p", &pid.to_string()])
            .timeout(PS_TIMEOUT);
        let Ok(out) = self.cmd.run(&spec) else {
            return Liveness::Unknown;
        };
        let text = out.stdout.trim();
        if out.success() && !text.is_empty() {
            return match proc_start {
                Some(want) if text == want => Liveness::Same,
                Some(_) => Liveness::Gone,
                None => Liveness::Unknown,
            };
        }
        // `ps -p` of a pid with no process: exit 1, nothing on stdout or stderr.
        let no_such_pid = !out.timed_out
            && out.code == Some(1)
            && text.is_empty()
            && out.stderr.trim().is_empty();
        if no_such_pid {
            Liveness::Gone
        } else {
            Liveness::Unknown
        }
    }

    /// The running job `row`, re-attached after a restart (this process holds no child of
    /// it), may still have its runner: `ps` says it is the same process, or cannot tell and
    /// the run is not yet [`RUN_OVERRUN_GRACE_SEC`] past the runner's own deadline. The tick,
    /// the restore and the checkout sweep all ask this, so a `ps` that fails under load never
    /// finishes the row (nor frees the checkout) of a runner still working.
    pub(in crate::review) fn runner_may_live(&self, row: &JobRow) -> bool {
        match self.liveness(row.pid, row.proc_start.as_deref()) {
            Liveness::Same => true,
            Liveness::Gone => false,
            Liveness::Unknown => {
                let started = row.started_at.as_deref().and_then(parse_iso);
                started.is_some_and(|t| {
                    let ran = (Utc::now() - t).num_seconds() as f64;
                    ran <= RUN_DEADLINE_SEC + RUN_OVERRUN_GRACE_SEC
                })
            }
        }
    }
}

/// How long past [`RUN_DEADLINE_SEC`] a runner `ps` cannot see is still waited for: the
/// runner checks its deadline between steps, so its last step (an agent call, a CI wait) may
/// run over by up to 30 min. After that its job row is finished.
const RUN_OVERRUN_GRACE_SEC: f64 = 3600.0;

/// A recorded process as `ps` sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Liveness {
    /// The pid runs and started at the recorded time.
    Same,
    /// No process has the pid, or another one does (it was reused), or no pid was recorded.
    Gone,
    /// `ps` could not tell, or the pid runs but no start time was recorded.
    Unknown,
}
