//! The comment intake (docs/BEHAVIOR.md, A.1.3 step 2, A.1.4): every comment a person wrote on the
//! board since the last look is routed once. It is queued on its card's memo (`waiting`)
//! for the relay to a running worker or for a comment wake (A.1.8), or noted on the card
//! when no worker can get it. A cursor in `meta` (`comment_cursor`) keeps the place, in the
//! same transaction as the routing, so no comment is routed twice. Its first run starts at
//! the newest history row: comments made before it are left alone.

use super::{Ctx, es};
use crate::domain::actor::SYNC_ACTOR;
use crate::domain::comment_route::{Autopilot, CardFacts, Route, for_a_person, noted, route};
use crate::domain::worker::WorkerState;
use crate::store::{Result, history, meta, projects, task_ops, tasks, worker_sync, workers};

/// What one intake did, by card id.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Intake {
    /// Cards whose comments wait for a worker.
    pub queued: Vec<String>,
    /// Cards that got a note saying why no worker gets them.
    pub noted: Vec<String>,
}

/// The new comments by card, in the order of each card's first one.
fn by_card(rows: &[history::HistoryRow]) -> Vec<(String, Vec<i64>)> {
    let mut cards: Vec<(String, Vec<i64>)> = Vec::new();
    for r in rows {
        match cards.iter_mut().find(|(id, _)| *id == r.task_id) {
            Some((_, ids)) => ids.push(r.id),
            None => cards.push((r.task_id.clone(), vec![r.id])),
        }
    }
    cards
}

/// Route every new human comment; `autopilot` says whether the autopilot runs now.
pub fn run_intake(ctx: &Ctx, autopilot: Autopilot) -> std::result::Result<Intake, String> {
    ctx.store
        .write(|tx| {
            let Some(cursor) = meta::comment_cursor(tx)? else {
                meta::set_comment_cursor(tx, history::max_id(tx)?)?;
                return Ok(Intake::default());
            };
            let rows = history::human_comments_after(tx, cursor)?;
            let Some(last) = rows.last().map(|r| r.id) else {
                return Ok(Intake::default());
            };
            let mut out = Intake::default();
            for (card_id, ids) in by_card(&rows) {
                route_card(ctx, tx, autopilot, &card_id, &ids, &mut out)?;
            }
            meta::set_comment_cursor(tx, last)?;
            Ok(out)
        })
        .map_err(es)
}

fn route_card(
    ctx: &Ctx,
    tx: &rusqlite::Connection,
    autopilot: Autopilot,
    card_id: &str,
    ids: &[i64],
    out: &mut Intake,
) -> Result<()> {
    let Some(card) = tasks::get(tx, &ctx.att_dir, card_id, Some(0))? else {
        return Ok(());
    };
    let current = workers::current(tx, card_id)?;
    let running_worker = current
        .as_ref()
        .is_some_and(|w| w.state == WorkerState::Running);
    let project_archived = projects::get(tx, &card.project_id)?.is_none_or(|p| p.archived);
    let facts = CardFacts {
        status: &card.status,
        archived: card.archived_at.is_some(),
        excluded: ctx.cfg.excluded(&card.project_id) || project_archived,
        autopilot,
        running_worker,
        worked_by_autopilot: current.is_some(),
        for_a_person: for_a_person(card.assignee.as_deref()),
    };
    match route(facts) {
        Route::Queue => {
            worker_sync::update(tx, card_id, |m| {
                for id in ids {
                    if !m.waiting.contains(id) {
                        m.waiting.push(*id);
                    }
                }
            })?;
            tracing::info!("comments: {card_id}: {} queued for a worker", ids.len());
            out.queued.push(card_id.to_string());
        }
        Route::Note(why) => {
            task_ops::comment(tx, card_id, &noted(&why), SYNC_ACTOR)?;
            tracing::info!("comments: {card_id}: noted ({why})");
            out.noted.push(card_id.to_string());
        }
        Route::Brief => {}
    }
    Ok(())
}

/// The intake while the autopilot is off or paused (the runner runs it on the sync's
/// schedule): comments for a running worker wait for the relay, the others are noted.
pub fn run_while_off(ctx: &Ctx, paused: bool) {
    let mode = if paused {
        Autopilot::Paused
    } else {
        Autopilot::Off
    };
    if let Err(e) = run_intake(ctx, mode) {
        tracing::warn!("comments: intake failed: {e}");
    }
}

#[cfg(test)]
#[path = "intake_tests.rs"]
mod tests;
