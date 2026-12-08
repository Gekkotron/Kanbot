//! Starting one worker (docs/ARCHITECTURE.md, "Dispatcher", step 4; docs/BEHAVIOR.md,
//! A.1.8): claim, brief, `se worktree create`, then record the worktree. Writes use the
//! actor `autopilot`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::brief::{BriefInput, render};
use super::caps::{Candidate, Caps, Refusal, check_claim, held_slots};
use super::discover::ProjectInfo;
use super::{Ctx, basename, es};
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::time::now_iso;
use crate::domain::worker::WorkerState;
use crate::ext::git;
use crate::ext::se::parse_created;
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
    /// A worker was started but its worktree is unknown: the card was blocked instead of
    /// started twice.
    Blocked(String),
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

/// The claim: the cap check and the insert of the `running` row in one transaction.
fn claim_row(
    conn: &Connection,
    caps: &Caps,
    high: &[String],
    project: &ProjectInfo,
    card_id: &str,
) -> Result<Claim> {
    let running = workers::running(conn)?;
    if running.iter().any(|w| w.task_id == card_id) {
        return Ok(Claim::AlreadyRunning);
    }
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

/// Undo a claim: the row goes, and the card goes `analyst -> approved` with the reason
/// (unless someone moved it meanwhile).
fn abandon(ctx: &Ctx, card_id: &str, row_id: i64, error: &str) {
    let comment = format!("autopilot: could not start a worker: {error}");
    let done = ctx.store.write(|tx| {
        match task_ops::move_to(
            tx,
            card_id,
            "approved",
            AUTOPILOT_ACTOR,
            Some(&comment),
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

/// Claim a card, brief a worker and start it.
pub fn start_card(
    ctx: &Ctx,
    caps: &Caps,
    high: &[String],
    project: &ProjectInfo,
    cand: &Candidate,
) -> Start {
    let card_id = cand.card_id.as_str();
    let Some(se_project) = project.se_project.as_deref() else {
        return Start::Skipped("no super.engineering project".into());
    };
    let row_id = match ctx
        .store
        .write(|tx| claim_row(tx, caps, high, project, card_id))
    {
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
    let label = {
        let short = short_title(&cand.title);
        format!("{card_id} {short}")
    };
    let created = ctx
        .store
        .read(|c| tasks::get_required(c, &ctx.att_dir, card_id, Some(0)))
        .map_err(es)
        .and_then(|card| write_brief(ctx, project, &card))
        .and_then(|brief| ctx.se().worktree_create(se_project, &brief, &label));
    let answer = match created {
        Ok(a) => a,
        Err(e) => {
            abandon(ctx, card_id, row_id, &e);
            return Start::Failed(e);
        }
    };
    let (worktree, target) = parse_created(&answer);
    let Some(worktree) = worktree else {
        return block_unknown(ctx, card_id, row_id, &answer);
    };
    let branch = git::current_branch(&*ctx.cmd, &ctx.cfg.tool_path(), Path::new(&worktree))
        .map_err(|e| tracing::warn!("dispatch: {card_id}: branch unknown: {e}"))
        .ok();
    let comment = format!(
        "autopilot: worker started in worktree {} (label \"{label}\")",
        basename(&worktree)
    );
    let stored = ctx.store.write(|tx| {
        worker_ops::set_launch(
            tx,
            row_id,
            &worktree,
            target.as_deref(),
            branch.as_deref(),
            &label,
        )?;
        task_ops::comment(tx, card_id, &comment, AUTOPILOT_ACTOR)
    });
    if let Err(e) = stored {
        tracing::error!("dispatch: {card_id}: worker started but not recorded: {e}");
    }
    Start::Started(label)
}

/// `se` started a worker but did not say where: blocking the card and keeping the claim
/// released stops the next pass from starting a second worker.
fn block_unknown(ctx: &Ctx, card_id: &str, row_id: i64, answer: &serde_json::Value) -> Start {
    let raw: String = answer.to_string().chars().take(200).collect();
    let why = format!("se worktree create answered without a worktree path: {raw}");
    let comment = format!("autopilot: worker started but its worktree is unknown ({why})");
    let _ = ctx.store.write(|tx| {
        let _ = task_ops::move_to(
            tx,
            card_id,
            "blocked",
            AUTOPILOT_ACTOR,
            Some(&comment),
            None,
            None,
        );
        worker_ops::release(
            tx,
            row_id,
            WorkerState::Blocked,
            AUTOPILOT_ACTOR,
            &now_iso(),
        )
    });
    Start::Blocked(why)
}

#[cfg(test)]
#[path = "start_tests.rs"]
mod tests;
