//! The sync's side of the worker recoveries (docs/BEHAVIOR.md, A.1.4 and A.1.8): read
//! whether a card's worker still has to be told its card came back, and clear that once the
//! text went out; read and write the card's `worker_stop` waiting episode.

use super::plan::{Actions, EpisodeChange, Send, Snapshot, UsageView};
use super::{Ctx, es};
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::provider::Provider;
use crate::store::recovery::{self, PATH_IDLE_NUDGE, PATH_WORKER_BLOCK, PATH_WORKER_STOP};
use crate::store::{settings, task_ops, workers};

/// The error line of the card's pending block resume, if it has one.
pub(super) fn pending_error(ctx: &Ctx, task_id: &str) -> Result<Option<String>, String> {
    let row = ctx
        .store
        .read(|c| recovery::get(c, task_id, PATH_WORKER_BLOCK))
        .map_err(es)?;
    Ok(row.filter(|r| r.pending).map(|r| r.error))
}

/// After a send: a delivered block resume is no longer pending.
pub(super) fn after_send(
    ctx: &Ctx,
    task_id: &str,
    send: &Send,
    delivered: bool,
) -> Result<(), String> {
    if !(delivered && send.block_resume) {
        return Ok(());
    }
    ctx.store
        .write(|tx| recovery::clear_pending(tx, task_id, PATH_WORKER_BLOCK))
        .map_err(es)
}

/// Fill the recovery inputs of the plan: the pending block resume, the card's stop episode,
/// and, for an idle worker, the episode's last resume and the usage view.
pub(super) fn fill(ctx: &Ctx, snap: &mut Snapshot) -> Result<(), String> {
    snap.block_resume = pending_error(ctx, &snap.card_id)?;
    snap.stop_episode = ctx
        .store
        .read(|c| recovery::get(c, &snap.card_id, PATH_WORKER_STOP))
        .map_err(es)?;
    snap.nudged_stay = ctx
        .store
        .read(|c| recovery::get(c, &snap.card_id, PATH_IDLE_NUDGE))
        .map_err(es)?
        .map(|e| e.episode);
    snap.stop_tried_at = match &snap.stop_episode {
        Some(e) if snap.state == "idle" => ctx
            .store
            .read(|c| recovery::last_resume(c, &snap.card_id, &e.started_at))
            .map_err(es)?,
        _ => None,
    };
    if snap.state == "idle" {
        let s = ctx.store.read(settings::current).map_err(es)?;
        // The worker waits on the usage of its own CLI, the one of its row.
        let provider = ctx
            .store
            .read(|c| workers::current(c, &snap.card_id))
            .map_err(es)?
            .map_or(Provider::Claude, |w| w.provider());
        snap.usage = UsageView {
            reset: ctx.usage.limit_reset(provider),
            held: ctx.usage.get(provider).hold(&s).is_some(),
        };
    }
    Ok(())
}

/// After the send: the autopilot's notes and the stop episode. A resume that did not go out
/// changes nothing, so the next pass plans it again.
pub(super) fn apply_stop(
    ctx: &Ctx,
    task_id: &str,
    acts: &Actions,
    delivered: bool,
) -> Result<(), String> {
    if !delivered
        && acts
            .send
            .as_ref()
            .is_some_and(|s| s.resumed.is_some() || s.nudge.is_some())
    {
        return Ok(());
    }
    for note in &acts.notes {
        ctx.store
            .write(|tx| task_ops::comment(tx, task_id, note, AUTOPILOT_ACTOR))
            .map_err(es)?;
    }
    ctx.store
        .write(|tx| match &acts.episode {
            EpisodeChange::Keep => Ok(()),
            EpisodeChange::Put(e) => recovery::put(tx, e),
            EpisodeChange::End => recovery::end(tx, task_id, PATH_WORKER_STOP).map(|_| ()),
        })
        .map_err(es)
}
