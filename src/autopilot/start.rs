//! Starting one worker (docs/ARCHITECTURE.md, "Dispatcher", step 4; docs/BEHAVIOR.md,
//! A.1.8): claim, brief, create the worktree, launch the agent in it, then record it. Writes
//! use the actor `autopilot`.

use std::collections::HashMap;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use rusqlite::Connection;

use super::brief::{BriefInput, render};
use super::caps::{Candidate, Caps, Refusal, check_claim, held_slots};
use super::discover::ProjectInfo;
use super::launch::{LaunchError, launch};
use super::start_end::{abandon, block_half_started, record_started, start_failed};
use super::{Ctx, basename, es};
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::time::now_iso;
#[cfg(test)]
use crate::domain::worker::WorkerState;
use crate::store::workers::NewWorker;
use crate::store::{Result, task_ops, tasks, worker_ops, workers};

/// Longest short title in a label.
const SHORT_TITLE: usize = 40;

pub const CLAIM_COMMENT: &str = "autopilot: claimed, starting a worktree";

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
    SeRefused(String),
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
/// slots for. A forced start has none. `reserved` are workers that count as running although
/// their row is not yet: the cards moved back from a worker block this pass, whose rows the
/// sync re-opens later (A.1.8, "Recovery of worker blocks").
#[derive(Clone, Copy)]
pub(super) struct Gate<'a> {
    pub caps: &'a Caps,
    pub high: &'a [String],
    pub reserved: &'a [workers::Worker],
}

/// The cap check of a claim, on the `running` workers: the board cap, the project's cap
/// (`max_workers` overrides the default) and the slots held for high-priority projects. The
/// gate's reserved workers count as running.
pub(super) fn check_slot(
    running: &[workers::Worker],
    gate: Gate,
    project_id: &str,
    max_workers: Option<i64>,
) -> Result<(), Refusal> {
    let Gate {
        caps,
        high,
        reserved,
    } = gate;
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
    let Some(gate) = gate else {
        let row = NewWorker::claim(card_id, &project.id, &now_iso());
        return Ok(Claim::Row(workers::insert(conn, &row)?));
    };
    if let Err(refusal) = check_slot(&running, gate, &project.id, project.max_workers) {
        return Ok(Claim::Refused(refusal));
    }
    let row = NewWorker::claim(card_id, &project.id, &now_iso());
    Ok(Claim::Row(workers::insert(conn, &row)?))
}

/// Write the brief to `<data dir>/briefs/<card>.md`.
fn write_brief(ctx: &Ctx, project: &ProjectInfo, card: &tasks::Task) -> Result<PathBuf, String> {
    let images: Vec<String> = card.attachments.iter().map(|a| a.path.clone()).collect();
    let cfg = &ctx.cfg;
    let text = render(&BriefInput {
        card_id: &card.id,
        project_name: &project.name,
        board_url: &cfg.board_url,
        board_id: &project.id,
        goal: &project.goal,
        title: &card.title,
        priority: &card.priority,
        size: &card.size,
        description: &card.description,
        acceptance: &card.acceptance,
        images: &images,
        target: &project.target,
        git_name: cfg.git_name.as_deref(),
        git_email: cfg.git_email.as_deref(),
        coauthor: &cfg.coauthor,
        gh_user: cfg.gh_user.as_deref(),
    });
    let dir = cfg.data_dir.join("briefs");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot write the brief: {e}"))?;
    let file = dir.join(format!("{}.md", card.id));
    std::fs::write(&file, text).map_err(|e| format!("cannot write the brief: {e}"))?;
    Ok(file)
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
    start_card_at(ctx, caps, high, &[], project, cand, Utc::now())
}

/// [`start_card`] with the time of the pass, which dates a recoverable failure's wait, and the
/// `reserved` workers that count as running (see [`Gate`]).
pub fn start_card_at(
    ctx: &Ctx,
    caps: &Caps,
    high: &[String],
    reserved: &[workers::Worker],
    project: &ProjectInfo,
    cand: &Candidate,
    now: DateTime<Utc>,
) -> Start {
    start(
        ctx,
        Some(Gate {
            caps,
            high,
            reserved,
        }),
        project,
        cand,
        now,
    )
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
    start(ctx, None, project, cand, now)
}

fn start(
    ctx: &Ctx,
    gate: Option<Gate>,
    project: &ProjectInfo,
    cand: &Candidate,
    now: DateTime<Utc>,
) -> Start {
    let card_id = cand.card_id.as_str();
    if project.se_project.is_none() || project.se_workspace.is_none() {
        return Start::Skipped("no super.engineering project or workspace".into());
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
            Some(CLAIM_COMMENT),
            None,
            Some("approved"),
        )
    });
    if let Err(e) = moved {
        let _ = ctx.store.write(|tx| worker_ops::delete(tx, row_id));
        return Start::Skipped(e.to_string());
    }
    tracing::info!("dispatch: {card_id}: claimed (approved -> analyst)");
    let short = short_title(&cand.title);
    let label = format!("{card_id} {short}");
    let card = ctx
        .store
        .read(|c| tasks::get_required(c, &ctx.att_dir, card_id, Some(0)))
        .map_err(es);
    // The model follows the card's size (A.1.8): small cards do not need a large model.
    let model = card
        .as_ref()
        .ok()
        .and_then(|c| ctx.cfg.worker_models.for_size(&c.size))
        .map(str::to_string);
    let launched = card
        .and_then(|card| write_brief(ctx, project, &card))
        .map_err(LaunchError::Create)
        .and_then(|brief| {
            let names = (card_id, short.as_str());
            launch(ctx, project, names, &label, model.as_deref(), &brief)
        });
    match launched {
        Ok(l) => {
            ctx.backoff.clear(card_id);
            tracing::info!(
                "dispatch: {card_id}: worker started in worktree {}",
                basename(&l.worktree)
            );
            record_started(ctx, card_id, row_id, &label, model.as_deref(), l);
            Start::Started(label)
        }
        Err(LaunchError::Create(e)) => start_failed(ctx, card_id, row_id, e, now),
        Err(LaunchError::Refused(e)) => {
            abandon(ctx, card_id, row_id, None, None);
            Start::SeRefused(e)
        }
        Err(LaunchError::Launch { worktree, error }) => {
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
