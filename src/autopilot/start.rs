//! Starting one worker (docs/ARCHITECTURE.md, "Dispatcher", step 4; docs/BEHAVIOR.md,
//! A.1.8): claim, brief, create the worktree, launch the agent in it, then record it. Writes
//! use the actor `autopilot`.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use rusqlite::Connection;

use super::brief::write as write_brief;
use super::caps::{Candidate, Caps, Refusal, check_claim, held_slots};
use super::discover::ProjectInfo;
use super::launch::{LaunchError, launch};
use super::model::worker_model;
use super::reopen::returning;
use super::start_end::{abandon, block_half_started, record_started, start_failed};
use super::{Ctx, basename, es};
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::launcher::display;
use crate::domain::provider::Provider;
use crate::domain::time::now_iso;
#[cfg(test)]
use crate::domain::worker::WorkerState;
use crate::ext::se::provider_refusal;
use crate::store::settings;
use crate::store::workers::NewWorker;
use crate::store::{Result, task_ops, tasks, worker_ops, workers};

/// Longest short title in a label.
const SHORT_TITLE: usize = 40;

pub const CLAIM_COMMENT: &str = "autopilot: claimed, starting a worktree";

/// Why a project's cards cannot start: its launcher (`se`, `orca`) holds no project or
/// workspace for it.
pub fn no_workspace(launcher: &str) -> String {
    format!("no {} project or workspace", display(launcher))
}

/// The run's error when `launcher` refuses a comment wake (docs/BEHAVIOR.md, A.1.8).
pub fn wake_refused(launcher: &str, error: &str) -> String {
    format!("{} refused a comment wake: {error}", display(launcher))
}

/// How starting a card ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    /// A worker runs in a new worktree; this is its label.
    Started(String),
    /// The caps or the hold rule say no; nothing was written.
    Refused(Refusal),
    /// Not started and not an error: the card is no longer Approved, or already has a
    /// worker.
    Skipped(String),
    /// `se` could not start it: the card went back to Approved.
    Failed(String),
    /// The card was blocked: its worktree exists but the agent did not start, or it failed
    /// [`MAX_FAILURES`] times in a row.
    Blocked(String),
    /// `se` refuses or is unavailable. The card went back to Approved without a comment and
    /// the pass must stop.
    SeRefused(String, Provider),
    /// The worktree exists but the agent did not start: the card was blocked. The launch is
    /// the same for every card, so the pass must stop.
    HalfStarted(String),
}

/// The first [`SHORT_TITLE`] characters of a title, cut at a word.
pub fn short_title(title: &str) -> String {
    let title = title.trim();
    let chars: Vec<char> = title.chars().collect();
    if chars.len() <= SHORT_TITLE {
        return title.to_string();
    }
    let cut = if chars[SHORT_TITLE].is_whitespace() {
        SHORT_TITLE
    } else {
        chars[..SHORT_TITLE]
            .iter()
            .rposition(|c| c.is_whitespace())
            .filter(|i| *i > 0)
            .unwrap_or(SHORT_TITLE)
    };
    chars[..cut]
        .iter()
        .collect::<String>()
        .trim_end()
        .to_string()
}

enum Claim {
    Row(i64),
    AlreadyRunning,
    Refused(Refusal),
}

/// What a claim must respect: the caps and the high-priority projects the hold rule keeps
/// slots for. A forced start has none.
#[derive(Clone, Copy)]
pub(super) struct Gate<'a> {
    pub caps: &'a Caps,
    pub high: &'a [String],
}

/// The cap check of a claim, on the `running` workers: the board cap, the project's cap
/// (`max_workers` overrides the default) and the slots held for high-priority projects. The
/// `reserved` workers count as running although their row is not yet: the rows the next sync
/// re-opens ([`returning`]), such as the cards moved back from a worker block (A.1.8).
pub(super) fn check_slot(
    running: &[workers::Worker],
    reserved: &[workers::Worker],
    gate: Gate,
    project_id: &str,
    max_workers: Option<i64>,
) -> Result<(), Refusal> {
    let Gate { caps, high } = gate;
    let reserved: Vec<&workers::Worker> = reserved
        .iter()
        .filter(|r| running.iter().all(|w| w.task_id != r.task_id))
        .collect();
    let mut by_project: HashMap<String, i64> = HashMap::new();
    for project in running
        .iter()
        .map(|w| &w.project_id)
        .chain(reserved.iter().map(|w| &w.project_id))
    {
        *by_project.entry(project.clone()).or_default() += 1;
    }
    let held = held_slots(project_id, &by_project, high);
    let here = by_project.get(project_id).copied().unwrap_or(0);
    check_claim(
        caps,
        project_id,
        caps.for_project(max_workers),
        (running.len() + reserved.len()) as i64,
        here,
        &held,
    )
}

/// The claim: the cap check and the insert of the `running` row in one transaction.
fn claim_row(
    conn: &Connection,
    gate: Option<Gate>,
    project: &ProjectInfo,
    card_id: &str,
) -> Result<Claim> {
    let running = workers::running(conn)?;
    if running.iter().any(|w| w.task_id == card_id) {
        return Ok(Claim::AlreadyRunning);
    }
    if let Some(gate) = gate
        && let Some(refusal) = refusal(conn, gate.caps, gate.high, project)?
    {
        return Ok(Claim::Refused(refusal));
    }
    let row = NewWorker::claim(card_id, &project.id, &now_iso());
    Ok(Claim::Row(workers::insert(conn, &row)?))
}

/// Why one more worker of `project` may not run now (the caps and the hold rule), read in
/// the caller's transaction; `None` when it may.
pub fn refusal(
    conn: &Connection,
    caps: &Caps,
    high: &[String],
    project: &ProjectInfo,
) -> Result<Option<Refusal>> {
    let running = workers::running(conn)?;
    let reserved = returning(conn)?;
    Ok(check_slot(
        &running,
        &reserved,
        Gate { caps, high },
        &project.id,
        project.max_workers,
    )
    .err())
}

/// Claim a card if the caps and the hold rule allow, brief a worker and start it. Uses
/// `Utc::now()`; the dispatcher calls [`start_card_at`].
pub fn start_card(
    ctx: &Ctx,
    caps: &Caps,
    high: &[String],
    project: &ProjectInfo,
    cand: &Candidate,
) -> Start {
    start_card_at(ctx, caps, high, project, cand, Utc::now())
}

/// [`start_card`] with the time of the pass, which dates a recoverable failure's wait.
pub fn start_card_at(
    ctx: &Ctx,
    caps: &Caps,
    high: &[String],
    project: &ProjectInfo,
    cand: &Candidate,
    now: DateTime<Utc>,
) -> Start {
    start(ctx, Some(Gate { caps, high }), project, cand, now, APPROVED)
}

/// A start a person asked for (`POST /api/tasks/{id}/start`): the same as [`start_card`]
/// without the caps and the hold rule. Uses `Utc::now()`; the dispatcher calls
/// [`start_forced_at`].
pub fn start_forced(ctx: &Ctx, project: &ProjectInfo, cand: &Candidate) -> Start {
    start_forced_at(ctx, project, cand, Utc::now())
}

/// [`start_forced`] with the time of the pass.
pub fn start_forced_at(
    ctx: &Ctx,
    project: &ProjectInfo,
    cand: &Candidate,
    now: DateTime<Utc>,
) -> Start {
    start(ctx, None, project, cand, now, APPROVED)
}

/// A start for a person's comment on a card that no worker can reach (A.1.8, comment
/// wakes): the card is claimed from the column it is in (`from`), within the caps. A start
/// that fails puts it back there.
pub fn start_for_comment(
    ctx: &Ctx,
    caps: &Caps,
    high: &[String],
    project: &ProjectInfo,
    cand: &Candidate,
    from: &str,
) -> Start {
    let from = From {
        status: from,
        comment: COMMENT_CLAIM,
    };
    start(
        ctx,
        Some(Gate { caps, high }),
        project,
        cand,
        Utc::now(),
        from,
    )
}

/// The column a start claims the card from, and the comment of the claim.
#[derive(Clone, Copy)]
struct From<'a> {
    status: &'a str,
    comment: &'a str,
}

const APPROVED: From = From {
    status: "approved",
    comment: CLAIM_COMMENT,
};

pub const COMMENT_CLAIM: &str = "autopilot: claimed for a person's comment, starting a worktree";

fn start(
    ctx: &Ctx,
    gate: Option<Gate>,
    project: &ProjectInfo,
    cand: &Candidate,
    now: DateTime<Utc>,
    from: From,
) -> Start {
    let card_id = cand.card_id.as_str();
    if project.se_project.is_none() || project.se_workspace.is_none() {
        return Start::Skipped(no_workspace(project.launcher));
    }
    let row_id = match ctx.store.write(|tx| claim_row(tx, gate, project, card_id)) {
        Ok(Claim::Row(id)) => id,
        Ok(Claim::AlreadyRunning) => return Start::Skipped("already has a worker".into()),
        Ok(Claim::Refused(r)) => return Start::Refused(r),
        Err(e) => return Start::Failed(e.to_string()),
    };
    let moved = ctx.store.write(|tx| {
        task_ops::move_to(
            tx,
            card_id,
            "analyst",
            AUTOPILOT_ACTOR,
            Some(from.comment),
            None,
            Some(from.status),
        )
    });
    if let Err(e) = moved {
        let _ = ctx.store.write(|tx| worker_ops::delete(tx, row_id));
        return Start::Skipped(e.to_string());
    }
    tracing::info!("dispatch: {card_id}: claimed ({} -> analyst)", from.status);
    let short = short_title(&cand.title);
    let label = format!("{card_id} {short}");
    let card = ctx
        .store
        .read(|c| tasks::get_required(c, &ctx.att_dir, card_id, Some(0)))
        .map_err(es);
    // The CLI and its model are the worker settings; Claude without a model follows the
    // card's size (A.1.8): small cards do not need a large model.
    let setting = ctx
        .store
        .read(settings::worker_settings)
        .map_err(|e| tracing::warn!("dispatch: {card_id}: worker settings unreadable: {e}"))
        .unwrap_or_default();
    let provider = setting.provider;
    let by_size = card
        .as_ref()
        .ok()
        .and_then(|c| ctx.cfg.worker_models.for_size(&c.size));
    let model = worker_model(provider, setting.model(), by_size);
    let launched = card
        .and_then(|card| write_brief(ctx, project, &card, provider))
        .map_err(LaunchError::Create)
        .and_then(|brief| {
            let names = (card_id, short.as_str());
            launch(
                ctx,
                project,
                names,
                &label,
                provider,
                model.as_deref(),
                &brief,
            )
        });
    match launched {
        Ok(l) => {
            ctx.backoff.clear(card_id);
            tracing::info!(
                "dispatch: {card_id}: worker started in worktree {}",
                basename(&l.worktree)
            );
            record_started(ctx, card_id, row_id, &label, provider, model.as_deref(), l);
            Start::Started(label)
        }
        Err(LaunchError::Create(e)) => start_failed(ctx, card_id, from.status, row_id, e, now),
        Err(LaunchError::Refused(e)) => {
            abandon(ctx, card_id, from.status, row_id, None, None);
            // No card can start on that CLI until it is fixed: hold every start on it.
            if provider_refusal(&e) {
                ctx.provider_holds.set(provider, now);
            }
            Start::SeRefused(e, provider)
        }
        Err(LaunchError::Launch { worktree, error }) => {
            // The row keeps the CLI and the model it was started on, so a comment wake of
            // the blocked card relaunches there.
            let stored = ctx
                .store
                .write(|tx| worker_ops::set_agent(tx, row_id, provider, model.as_deref()));
            if let Err(e) = stored {
                tracing::warn!("dispatch: {card_id}: worker CLI not recorded: {e}");
            }
            block_half_started(ctx, card_id, row_id, &label, &worktree, &error, now)
        }
    }
}

#[cfg(test)]
#[path = "start_launch_tests.rs"]
mod launch_tests;
#[cfg(test)]
#[path = "start_retry_tests.rs"]
mod retry_tests;
#[cfg(test)]
#[path = "start_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "start_worker_tests.rs"]
mod worker_tests;
