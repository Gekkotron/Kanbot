//! A review lost at a restart (docs/BEHAVIOR.md, A.2.2): its process is gone, but the card
//! still waits in Testing, so the job goes back in the queue once instead of being dropped.

use std::path::Path;

use serde_json::{Value, json};

use super::REVIEW_KEY;
use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::time::now_iso;
use crate::store::command_ops::{self, JobRow};
use crate::store::{Result, Store, task_ops, tasks};

/// The comment left on a card whose review is queued again.
pub const REQUEUED_COMMENT: &str =
    "review: the review was interrupted by a restart, queued it again";

/// Queue the lost running job `row` again when its card is still an unarchived Testing card
/// and the job was not queued again before. One transaction: the job goes back to queued,
/// the lost run is not counted, the card gets a comment. `false` (nothing changed) when the
/// job must be dropped; a store error counts as `false` too.
pub(super) fn requeue_lost(store: &Store, att_dir: &Path, row: &JobRow) -> bool {
    match try_requeue(store, att_dir, row) {
        Ok(requeued) => requeued,
        Err(e) => {
            tracing::warn!(
                "review: could not queue the job of {} again: {e}",
                row.task_id
            );
            false
        }
    }
}

fn try_requeue(store: &Store, att_dir: &Path, row: &JobRow) -> Result<bool> {
    store.write(|tx| {
        let Some(task) = tasks::get(tx, att_dir, &row.task_id, Some(0))? else {
            return Ok(false);
        };
        if task.status != "testing" || task.archived_at.is_some() {
            return Ok(false);
        }
        let Ok(Value::Object(mut ctx)) = serde_json::from_str::<Value>(&row.ctx) else {
            return Ok(false);
        };
        // A fix's brief was taken by the lost run, which may have pushed already.
        if ctx.get("requeued") == Some(&json!(true)) || ctx.get("mode") == Some(&json!("fix")) {
            return Ok(false);
        }
        ctx.insert("requeued".into(), json!(true));
        let ctx = Value::Object(ctx).to_string();
        command_ops::requeue(tx, REVIEW_KEY, &row.task_id, &ctx, &now_iso())?;
        command_ops::bump_runs(tx, REVIEW_KEY, &row.task_id, -1)?;
        task_ops::comment(tx, &row.task_id, REQUEUED_COMMENT, REVIEW_ACTOR)?;
        Ok(true)
    })
}

#[cfg(test)]
#[path = "requeue_tests.rs"]
mod tests;
