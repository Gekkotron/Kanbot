//! A queued `auto` review whose process the queue could not spawn when it came to start it
//! (docs/BEHAVIOR.md, A.2.8, T-579): it was announced when it was queued, so without this the
//! card would sit in Testing showing `trying again (k of 3)` with nothing scheduled.

use chrono::Utc;

use super::{Heads, due_again, heads, is_auto};
use crate::review::queue::ReviewService;
use crate::store::command_ops::JobRow;
use crate::store::tasks;

impl ReviewService {
    /// What [`Self::queued_spawn_failed`] needs, read before the queue spawns the queued
    /// job `job`: the PR head rows of its card when it is an `auto` review, else `None`.
    pub(in crate::review) fn before_queued_spawn(&self, job: &JobRow) -> Option<Heads> {
        if !is_auto(job) {
            return None;
        }
        self.store
            .read(|c| heads(c, &job.task_id))
            .inspect_err(|e| tracing::warn!("review again: no head rows of {}: {e}", job.task_id))
            .ok()
    }

    /// The queue could not spawn the process of the queued `auto` review `job` (T-579), a
    /// retry or not: while its card is still in Testing the run is due again, as for a
    /// retry whose spawn fails at once ([`due_again`](super::due_again)), so the card is
    /// never left waiting with nothing scheduled. Never fails.
    pub(in crate::review) fn queued_spawn_failed(&self, job: &JobRow, heads: &Heads) {
        let id = job.task_id.as_str();
        let noted = self.store.write(|tx| {
            let Some(task) = tasks::get(tx, &self.att_dir, id, Some(0))? else {
                return Ok(false);
            };
            if task.status != "testing" || task.archived_at.is_some() {
                return Ok(false);
            }
            due_again(tx, id, &task.moved_at, heads, Utc::now())?;
            Ok(true)
        });
        match noted {
            Ok(true) => tracing::warn!("review again: {id}: queued review could not start"),
            Ok(false) => {}
            Err(e) => tracing::warn!("review again: could not note the failed start of {id}: {e}"),
        }
    }
}

#[cfg(test)]
#[path = "again_queued_tests.rs"]
mod tests;
