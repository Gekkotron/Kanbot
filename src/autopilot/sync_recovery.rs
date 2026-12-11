//! The sync's side of the worker-block recovery (docs/BEHAVIOR.md, A.1.4 and A.1.8): read
//! whether a card's worker still has to be told its card came back, and clear that once the
//! text went out.

use super::plan::Send;
use super::{Ctx, es};
use crate::store::recovery::{self, PATH_WORKER_BLOCK};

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
