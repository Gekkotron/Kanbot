//! What a person can ask of the Review button besides Review & merge (docs/BEHAVIOR.md,
//! A.2.10): Review only, Fix now with their own brief, and Force, which lifts the "must be
//! in testing" rule and replaces the card's queued or running review instead of refusing.
//! A request with mode `merge` and no force is today's Review & merge, refused and submitted
//! exactly as before ([`ReviewService::refusal`], [`ReviewService::submit_by_hand`]).

use std::time::Duration;

use rusqlite::Connection;

use super::auto::pr_url_for;
use super::queue::{ReviewService, Submitted, lock};
use super::{Mode, REVIEW_KEY, pending_brief_path};
use crate::autopilot::discover::NO_GH_USER;
use crate::domain::provider::Provider;
use crate::domain::worker::WorkerState;
use crate::ext::cmd::CmdSpec;
use crate::store::tasks::Task;
use crate::store::{Result, StoreError, command_ops, workers};

/// Refusal of a fix while the card's own worker may still push to the branch.
pub const WORKER_ALIVE: &str =
    "the worker is still running on this branch; comment on the card instead";
/// Longest fix brief accepted, in characters.
pub const MAX_BRIEF_CHARS: usize = 20_000;
const KILL_TIMEOUT: Duration = Duration::from_secs(5);

/// A press of the Review button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// [`Mode::Button`] (merge), [`Mode::ReviewOnly`] or [`Mode::Fix`].
    pub mode: Mode,
    pub force: bool,
    /// The fix brief, for [`Mode::Fix`].
    pub brief: Option<String>,
    /// The reviewer of this run; `None` follows the `review_provider` setting.
    pub reviewer: Option<Provider>,
}

impl Request {
    /// Today's Review & merge: no body, or one that asks for nothing more.
    pub fn is_plain(&self) -> bool {
        self.mode == Mode::Button && !self.force && self.reviewer.is_none()
    }
}

/// What a forced request did to the card's earlier job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replaced {
    Running,
    Queued,
}

/// The card's current worker is running and its agent was not seen gone: it may still push.
pub fn worker_alive(conn: &Connection, task_id: &str) -> Result<bool> {
    Ok(workers::current(conn, task_id)?
        .is_some_and(|w| w.state == WorkerState::Running && w.gone_since.is_none()))
}

impl ReviewService {
    /// Why `req` cannot start for this card, or `None`. Without force the rules of
    /// Review & merge hold; force lifts "must be in testing" (merging still needs it) and
    /// "already queued or running". A fix never runs while the card's worker is alive.
    pub fn request_refusal(
        &self,
        conn: &Connection,
        task: &Task,
        req: &Request,
    ) -> Result<Option<String>> {
        if task.archived_at.is_some() {
            return Ok(Some("card is archived".into()));
        }
        if task.status != "testing" {
            if !req.force {
                return Ok(Some(format!(
                    "card must be in testing (is {})",
                    task.status
                )));
            }
            if req.mode == Mode::Button {
                return Ok(Some(format!(
                    "merging needs the card in testing (is {}); use Review only or Fix now",
                    task.status
                )));
            }
        }
        if pr_url_for(task).is_none() {
            return Ok(Some("card has no PR (agent status or pr link)".into()));
        }
        if !req.force && command_ops::get_job(conn, REVIEW_KEY, &task.id)?.is_some() {
            return Ok(Some(
                "a review is already queued or running for this card".into(),
            ));
        }
        if self.account_of(conn, &task.project_id).is_none() {
            return Ok(Some(NO_GH_USER.into()));
        }
        if req.mode == Mode::Fix && worker_alive(conn, &task.id)? {
            return Ok(Some(WORKER_ALIVE.into()));
        }
        Ok(None)
    }

    /// Submit `req` for `task` (already checked by [`request_refusal`](Self::request_refusal)).
    /// Force first stops the card's earlier job; a fix leaves its brief for the runner.
    /// `fresh_budget`: a person's request starts the run budget over.
    pub fn submit_request(
        &self,
        task: &Task,
        req: &Request,
        fresh_budget: bool,
    ) -> Result<(Submitted, Option<Replaced>)> {
        let replaced = if req.force {
            self.stop_job(&task.id)?
        } else {
            None
        };
        if req.mode == Mode::Fix {
            self.leave_brief(&task.id, req.brief.as_deref().unwrap_or(""))?;
        }
        let submitted = self.submit_with_reviewer(
            &task.id,
            &task.project_id,
            &task.title,
            req.mode,
            fresh_budget,
            req.reviewer,
        )?;
        Ok((submitted, replaced))
    }

    fn leave_brief(&self, task_id: &str, brief: &str) -> Result<()> {
        let path = pending_brief_path(&self.cfg.runs_dir, task_id);
        let io = |e: std::io::Error| StoreError::Invalid(format!("cannot write the brief: {e}"));
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        std::fs::write(&path, brief).map_err(io)
    }

    /// Stop the card's review job: a queued one is dropped; a running one has its process
    /// group sent SIGTERM and finishes without counting as a run. What was there.
    pub fn stop_job(&self, task_id: &str) -> Result<Option<Replaced>> {
        let _gate = lock(&self.gate);
        let Some(job) = self
            .store
            .read(|c| command_ops::get_job(c, REVIEW_KEY, task_id))?
        else {
            return Ok(None);
        };
        if !job.running {
            self.store
                .write(|tx| command_ops::delete_job(tx, REVIEW_KEY, task_id))?;
            self.publish_jobs(task_id);
            return Ok(Some(Replaced::Queued));
        }
        let handle = lock(&self.live).get(task_id).cloned();
        let pid = match handle {
            Some(h) => h.poll().is_none().then_some(h.pid),
            // Started before a restart: only a process proven to be the review is signalled.
            None => job
                .pid
                .filter(|_| self.same_process(job.pid, job.proc_start.as_deref()))
                .and_then(|p| u32::try_from(p).ok()),
        };
        if let Some(pid) = pid {
            self.kill_group(pid);
        }
        self.finish(task_id, None, true);
        Ok(Some(Replaced::Running))
    }

    /// SIGTERM to the process group of a job (it leads its own session).
    fn kill_group(&self, pid: u32) {
        let spec = CmdSpec::new("kill")
            .args(["-TERM", "--", &format!("-{pid}")])
            .timeout(KILL_TIMEOUT);
        match self.cmd.run(&spec) {
            Ok(out) if out.success() => {}
            Ok(out) => tracing::warn!("review: kill -{pid} failed: {}", out.stderr.trim()),
            Err(e) => tracing::warn!("review: kill -{pid} failed: {e}"),
        }
    }
}

#[cfg(test)]
#[path = "manual_tests.rs"]
mod tests;
