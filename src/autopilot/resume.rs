//! Bringing back a worker whose agent is gone (docs/BEHAVIOR.md, A.1.8 step 5): after a
//! restart of the machine or of super.engineering, a running worker whose worktree is still
//! on disk gets a new agent in the same worktree, up to [`MAX_RETRIES`] times per start,
//! each one later than the one before. Only when that is used up, or when the worktree is
//! gone, is the card blocked.

use std::path::Path;

use chrono::Utc;

use super::config::GONE_AFTER_SECS;
use super::{Ctx, es};
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::question::{MARKER, RELAY_PREFIX, SENT_ON_RESUME, pending_question};
use crate::domain::retry::{MAX_RETRIES, retry_delay_secs};
use crate::domain::time::{now_iso, parse_iso};
use crate::domain::worker::WorkerState;
use crate::ext::se::is_refusal;
use crate::store::workers::Worker;
use crate::store::{StoreError, history, task_ops, tasks, worker_ops, worker_sync, workers};

/// How the comment of a resume starts; resumes are counted from these comments.
const RESUMED: &str = "autopilot: the worker was gone, resumed it in ";

/// What to do with a running worker whose agent is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoneStep {
    Wait,
    /// Start a new agent in the worktree; the number of this resume (1-based).
    Resume(u32),
    Block,
}

/// The step for a worker gone for `gone_secs` that was resumed `done` times. The first
/// resume waits the usual [`GONE_AFTER_SECS`] (a super.engineering restart re-finds its
/// agents in that time); later ones wait at least the retry delay. Blocking waits
/// [`GONE_AFTER_SECS`] too.
pub fn gone_step(gone_secs: i64, done: u32, worktree_on_disk: bool) -> GoneStep {
    if done < MAX_RETRIES && worktree_on_disk {
        let attempt = done + 1;
        if gone_secs >= GONE_AFTER_SECS.max(retry_delay_secs(attempt)) {
            return GoneStep::Resume(attempt);
        }
        return GoneStep::Wait;
    }
    if gone_secs >= GONE_AFTER_SECS {
        GoneStep::Block
    } else {
        GoneStep::Wait
    }
}

/// How often this start of the worker was resumed: the autopilot's resume comments on the
/// card since the row started.
fn resumes(ctx: &Ctx, w: &Worker) -> Result<u32, String> {
    let rows = ctx
        .store
        .read(|c| history::for_task(c, &w.task_id, None))
        .map_err(es)?;
    let n = rows
        .iter()
        .filter(|r| r.actor == AUTOPILOT_ACTOR && r.ts >= w.started)
        .filter(|r| r.comment.as_deref().is_some_and(|c| c.starts_with(RESUMED)))
        .count();
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

/// The step for a running worker, `None` when it has no worktree or is not gone.
pub fn step_for(ctx: &Ctx, w: &Worker) -> Result<Option<GoneStep>, String> {
    let (Some(wt), Some(gone)) = (&w.worktree, &w.gone_since) else {
        return Ok(None);
    };
    let Some(since) = parse_iso(gone) else {
        return Ok(None);
    };
    let secs = (Utc::now() - since).num_seconds();
    let on_disk = Path::new(wt).is_dir();
    Ok(Some(gone_step(secs, resumes(ctx, w)?, on_disk)))
}

/// Whether the card is still being worked on (only those are resumed or blocked).
fn working(ctx: &Ctx, task_id: &str) -> Result<bool, String> {
    let card = ctx
        .store
        .read(|c| tasks::get(c, &ctx.att_dir, task_id, Some(0)))
        .map_err(es)?;
    Ok(card.is_some_and(|c| matches!(c.status.as_str(), "analyst" | "in_progress")))
}

/// What the resume prompt says about the lost agent's open question, if it had one: the
/// question, then the human's answer or a request to ask again, with the history ids of
/// the answer (empty without one).
fn open_question(ctx: &Ctx, w: &Worker) -> Result<Option<(String, Vec<i64>)>, String> {
    let rows = ctx
        .store
        .read(|c| history::for_task(c, &w.task_id, None))
        .map_err(es)?;
    let Some(p) = pending_question(&rows, &w.started) else {
        return Ok(None);
    };
    let mut text = format!(
        "\n\nBefore the restart you asked the human: {}\n\n",
        p.question
    );
    match &p.answer {
        Some(answer) => text.push_str(&format!("{RELAY_PREFIX}{answer}")),
        None => text.push_str(&format!(
            "There is no answer yet. If you still need one, end your turn with a line \
             starting with `{MARKER}` and the question again."
        )),
    }
    Ok(Some((text, p.answer_ids)))
}

/// The prompt of a resumed agent: what happened, where the card is, the first brief, then
/// the open question.
fn prompt(ctx: &Ctx, task_id: &str, question: Option<&str>) -> String {
    let brief = std::fs::read_to_string(ctx.cfg.data_dir.join(format!("briefs/{task_id}.md")))
        .unwrap_or_default();
    let mut text = format!(
        "You are resuming card {task_id}: the agent working on it was lost (the app or the \
         machine restarted). This is the same worktree, with the earlier work in it. Read the \
         card and its history ({}/api/tasks/{task_id}) and `git log` to see what was already \
         done, then continue from where it stopped.",
        ctx.cfg.board_url
    );
    if !brief.trim().is_empty() {
        text.push_str(" The original brief follows.\n\n");
        text.push_str(brief.trim_end());
    }
    if let Some(q) = question {
        text.push_str(q);
    }
    text
}

/// Start a new agent for `w`. `Ok(true)` when it runs; `Ok(false)` when the row moved
/// meanwhile, or when the launch failed and the card was blocked instead. A refusal from
/// `se` is an error: nothing changes and the next pass tries again.
fn resume(ctx: &Ctx, w: &Worker, attempt: u32) -> Result<bool, String> {
    let wt = w.worktree.as_deref().unwrap_or_default();
    let question = open_question(ctx, w)?;
    let text = prompt(ctx, &w.task_id, question.as_ref().map(|q| q.0.as_str()));
    let answer_ids = question.map(|q| q.1).unwrap_or_default();
    // The same model as the lost agent: the card was started on it.
    let model = w.model.as_deref();
    let answer =
        match ctx
            .launcher_of(&w.project_id)
            .launch(wt, w.provider(), model, &w.label, &text)
        {
            Ok(a) => a,
            Err(e) if is_refusal(&e) => return Err(e),
            Err(e) => {
                let minutes = GONE_AFTER_SECS / 60;
                let comment = format!(
                    "autopilot: the worker is gone (no agent in {wt} for {minutes} min) and could \
                 not be resumed: {e}"
                );
                block(ctx, w, &comment)?;
                return Ok(false);
            }
        };
    let target = answer.target;
    let comment = format!("{RESUMED}{wt} (attempt {attempt} of {MAX_RETRIES})");
    ctx.store
        .write(|tx| {
            if !worker_ops::set_resumed(tx, w.id, target.as_deref(), &now_iso())? {
                return Ok(false);
            }
            task_ops::comment(tx, &w.task_id, &comment, AUTOPILOT_ACTOR)?;
            if !answer_ids.is_empty() {
                task_ops::comment(tx, &w.task_id, SENT_ON_RESUME, AUTOPILOT_ACTOR)?;
                // The answer went out in the prompt: the relay must not send it again.
                worker_sync::update(tx, &w.task_id, |m| {
                    m.waiting.retain(|id| !answer_ids.contains(id));
                    for id in &answer_ids {
                        if !m.relayed.contains(id) {
                            m.relayed.push(*id);
                        }
                    }
                })?;
            }
            Ok(true)
        })
        .map_err(es)
}

/// Move the card of `w` to `blocked` with `comment` and release the row `blocked`, if the
/// card is still in `analyst` or `in_progress`. `Ok(true)` when it was blocked.
pub fn block(ctx: &Ctx, w: &Worker, comment: &str) -> Result<bool, String> {
    ctx.store
        .write(|tx| {
            let Some(card) = tasks::get(tx, &ctx.att_dir, &w.task_id, Some(0))? else {
                return Ok(false);
            };
            if !matches!(card.status.as_str(), "analyst" | "in_progress") {
                return Ok(false);
            }
            match task_ops::move_to(
                tx,
                &w.task_id,
                "blocked",
                AUTOPILOT_ACTOR,
                Some(comment),
                None,
                Some(&card.status),
            ) {
                Ok(()) => {}
                Err(StoreError::Conflict(_)) => return Ok(false),
                Err(e) => return Err(e),
            }
            worker_ops::release(tx, w.id, WorkerState::Blocked, AUTOPILOT_ACTOR, &now_iso())
        })
        .map_err(es)
}

/// Resume every running worker that is gone long enough and may still be resumed. Returns
/// the card ids resumed. A card that cannot be resumed is blocked here (and not listed).
/// Only the workers of a launcher in `answered` (it answered this run's inventory) are
/// considered; the others wait, whether their launcher was down or not read at all: a launch
/// could fail over a passing outage and block the card.
pub fn resume_gone(ctx: &Ctx, answered: &[&str]) -> Vec<String> {
    let running = match ctx.store.read(workers::running) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("dispatch: cannot read the workers: {e}");
            return Vec::new();
        }
    };
    let mut resumed = Vec::new();
    for w in running {
        if !answered.contains(&ctx.launcher_kind(&w.project_id)) {
            continue;
        }
        let outcome = step_for(ctx, &w).and_then(|step| match step {
            Some(GoneStep::Resume(n)) if working(ctx, &w.task_id)? => resume(ctx, &w, n),
            _ => Ok(false),
        });
        match outcome {
            Ok(true) => resumed.push(w.task_id),
            Ok(false) => {}
            Err(e) => tracing::warn!("dispatch: {}: cannot resume the worker: {e}", w.task_id),
        }
    }
    resumed
}

#[cfg(test)]
#[path = "resume_tests.rs"]
mod tests;
