//! Starting one worker (docs/ARCHITECTURE.md, "Dispatcher", step 4; docs/BEHAVIOR.md,
//! A.1.8): claim, brief, create the worktree, launch the agent in it, then record it. Writes
//! use the actor `autopilot`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::backoff::MAX_FAILURES;
use super::brief::{BriefInput, render};
use super::caps::{Candidate, Caps, Refusal, check_claim, held_slots};
use super::discover::ProjectInfo;
use super::launch::{LaunchError, Launched, launch};
use super::{Ctx, basename, es};
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::time::now_iso;
use crate::domain::worker::WorkerState;
use crate::ext::git;
use crate::store::workers::NewWorker;
use crate::store::{Result, StoreError, task_ops, tasks, worker_ops, workers};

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
/// slots for. A forced start has none.
#[derive(Clone, Copy)]
struct Gate<'a> {
    caps: &'a Caps,
    high: &'a [String],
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
    let Some(Gate { caps, high }) = gate else {
        let row = NewWorker::claim(card_id, &project.id, &now_iso());
        return Ok(Claim::Row(workers::insert(conn, &row)?));
    };
    let mut by_project: HashMap<String, i64> = HashMap::new();
    for w in &running {
        *by_project.entry(w.project_id.clone()).or_default() += 1;
    }
    let held = held_slots(&project.id, &by_project, high);
    let here = by_project.get(&project.id).copied().unwrap_or(0);
    if let Err(refusal) = check_claim(
        caps,
        &project.id,
        caps.for_project(project.max_workers),
        running.len() as i64,
        here,
        &held,
    ) {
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

/// Undo a claim: the row goes, and the card goes `analyst -> approved` (unless someone moved
/// it meanwhile), with the reason as a comment when there is one.
fn abandon(ctx: &Ctx, card_id: &str, row_id: i64, comment: Option<&str>) {
    let done = ctx.store.write(|tx| {
        match task_ops::move_to(
            tx,
            card_id,
            "approved",
            AUTOPILOT_ACTOR,
            comment,
            None,
            Some("analyst"),
        ) {
            Ok(()) | Err(StoreError::Conflict(_)) => {}
            Err(e) => return Err(e),
        }
        worker_ops::delete(tx, row_id)?;
        Ok(())
    });
    if let Err(e) = done {
        tracing::error!("dispatch: {card_id}: cannot undo the claim: {e}");
    }
}

/// Claim a card if the caps and the hold rule allow, brief a worker and start it.
pub fn start_card(
    ctx: &Ctx,
    caps: &Caps,
    high: &[String],
    project: &ProjectInfo,
    cand: &Candidate,
) -> Start {
    start(ctx, Some(Gate { caps, high }), project, cand)
}

/// A start a person asked for (`POST /api/tasks/{id}/start`): the same as [`start_card`]
/// without the caps and the hold rule.
pub fn start_forced(ctx: &Ctx, project: &ProjectInfo, cand: &Candidate) -> Start {
    start(ctx, None, project, cand)
}

fn start(ctx: &Ctx, gate: Option<Gate>, project: &ProjectInfo, cand: &Candidate) -> Start {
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
        Err(LaunchError::Create(e)) => start_failed(ctx, card_id, row_id, e),
        Err(LaunchError::Refused(e)) => {
            abandon(ctx, card_id, row_id, None);
            Start::SeRefused(e)
        }
        Err(LaunchError::Launch { worktree, error }) => {
            block_half_started(ctx, card_id, row_id, &label, &worktree, &error)
        }
    }
}

/// Store the worktree, the target, the branch and the model, and comment.
fn record_started(
    ctx: &Ctx,
    card_id: &str,
    row_id: i64,
    label: &str,
    model: Option<&str>,
    l: Launched,
) {
    let branch = l.branch.or_else(|| {
        git::current_branch(&*ctx.cmd, &ctx.cfg.tool_path(), Path::new(&l.worktree))
            .map_err(|e| tracing::warn!("dispatch: {card_id}: branch unknown: {e}"))
            .ok()
    });
    let model_part = model.map(|m| format!(", model {m}")).unwrap_or_default();
    let comment = format!(
        "autopilot: worker started in worktree {} (label \"{label}\"{model_part})",
        basename(&l.worktree)
    );
    let stored = ctx.store.write(|tx| {
        worker_ops::set_launch(
            tx,
            row_id,
            &l.worktree,
            l.target.as_deref(),
            branch.as_deref(),
            label,
        )?;
        worker_ops::set_model(tx, row_id, model)?;
        task_ops::comment(tx, card_id, &comment, AUTOPILOT_ACTOR)
    });
    if let Err(e) = stored {
        tracing::error!("dispatch: {card_id}: worker started but not recorded: {e}");
    }
}

/// No worktree: back to Approved with the reason, and into the back-off. The
/// [`MAX_FAILURES`]th failure in a row blocks the card instead.
fn start_failed(ctx: &Ctx, card_id: &str, row_id: i64, error: String) -> Start {
    if ctx.backoff.record_failure(card_id) < MAX_FAILURES {
        let comment = format!("autopilot: could not start a worker: {error}");
        abandon(ctx, card_id, row_id, Some(&comment));
        return Start::Failed(error);
    }
    ctx.backoff.clear(card_id);
    let comment =
        format!("autopilot: could not start a worker {MAX_FAILURES} times in a row: {error}");
    block(ctx, card_id, row_id, &comment, None);
    Start::Blocked(error)
}

/// The worktree exists but the agent did not start, even after the transient retries of
/// [`launch`]. Starting the card again would create a second worktree, so the card is
/// blocked for a human; the row keeps the worktree.
fn block_half_started(
    ctx: &Ctx,
    card_id: &str,
    row_id: i64,
    label: &str,
    worktree: &str,
    error: &str,
) -> Start {
    let comment =
        format!("autopilot: worktree {worktree} was created but the worker did not start: {error}");
    block(ctx, card_id, row_id, &comment, Some((worktree, label)));
    Start::HalfStarted(format!("worktree {worktree}: {error}"))
}

/// Move the card to `blocked` and release its row `blocked` (nothing retries it). A card a
/// person moved meanwhile stays where it is, and gets the reason as a plain comment.
fn block(ctx: &Ctx, card_id: &str, row_id: i64, comment: &str, worktree: Option<(&str, &str)>) {
    let done = ctx.store.write(|tx| {
        if let Some((worktree, label)) = worktree {
            worker_ops::set_launch(tx, row_id, worktree, None, None, label)?;
        }
        match task_ops::move_to(
            tx,
            card_id,
            "blocked",
            AUTOPILOT_ACTOR,
            Some(comment),
            None,
            Some("analyst"),
        ) {
            Ok(()) => {}
            Err(StoreError::Conflict(_)) => {
                task_ops::comment(tx, card_id, comment, AUTOPILOT_ACTOR)?
            }
            Err(e) => return Err(e),
        }
        worker_ops::release(
            tx,
            row_id,
            WorkerState::Blocked,
            AUTOPILOT_ACTOR,
            &now_iso(),
        )?;
        Ok(())
    });
    if let Err(e) = done {
        tracing::error!("dispatch: {card_id}: cannot block the card: {e}");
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
