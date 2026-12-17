//! A review lost at a restart (docs/BEHAVIOR.md, A.2.2): its process is gone, but the card
//! still waits in Testing, so the job goes back in the queue once instead of being dropped.
//! Also the queue's whole restore after a restart.

use std::path::Path;

use serde_json::{Value, json};

use super::REVIEW_KEY;
use super::queue::{ReviewService, lock};
use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::time::{now_iso, parse_iso};
use crate::store::command_ops::{self, JobRow};
use crate::store::{Result, Store, task_ops, tasks};

/// A queued job older than this is dropped when the server restarts.
const ORPHAN_TTL_SECS: i64 = 7 * 24 * 3600;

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

impl ReviewService {
    /// After a restart: running jobs are kept when their runner may live (its pid is alive
    /// and started at the recorded time, or `ps` cannot tell within the run's deadline;
    /// [`ReviewService::runner_may_live`]) and the next tick follows them; a lost one of a
    /// Testing card is queued again once ([`requeue_lost`]); queued jobs of a deleted or
    /// archived card, or older than seven days, are dropped; then the queue is drained.
    pub fn restore(&self) {
        let _gate = lock(&self.gate);
        let rows = self
            .store
            .read(|c| command_ops::list_jobs(c, REVIEW_KEY))
            .unwrap_or_default();
        let cutoff = chrono::Utc::now() - chrono::Duration::seconds(ORPHAN_TTL_SECS);
        for row in rows {
            let keep = if row.running {
                self.runner_may_live(&row) || requeue_lost(&self.store, &self.att_dir, &row)
            } else {
                self.queued_job_is_live(&row, cutoff)
            };
            if !keep {
                let dropped = self
                    .store
                    .write(|tx| command_ops::delete_job(tx, REVIEW_KEY, &row.task_id));
                if let Err(e) = dropped {
                    tracing::warn!("review: could not drop the job of {}: {e}", row.task_id);
                }
                self.publish_jobs(&row.task_id);
            }
        }
        self.drain_locked();
    }

    fn queued_job_is_live(&self, row: &JobRow, cutoff: chrono::DateTime<chrono::Utc>) -> bool {
        let fresh = parse_iso(&row.queued_at).is_some_and(|t| t >= cutoff);
        let card = self
            .store
            .read(|c| tasks::get(c, &self.att_dir, &row.task_id, Some(0)));
        fresh && matches!(card, Ok(Some(t)) if t.archived_at.is_none())
    }
}

#[cfg(test)]
#[path = "requeue_tests.rs"]
mod tests;
