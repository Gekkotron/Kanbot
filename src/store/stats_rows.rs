//! The raw facts the statistics page is computed from (docs/BEHAVIOR.md, A.3.3). Read-only.

use rusqlite::Connection;

use super::Result;
use crate::stats::{Merged, Move, Rows, Slot};

/// Every move, oldest first (through `idx_history_action`).
pub(crate) const MOVES: &str = "SELECT h.task_id, t.project_id, h.ts, COALESCE(h.to_status, '') \
     FROM task_history h JOIN tasks t ON t.id = h.task_id WHERE h.action = 'move' ORDER BY h.id";
/// The `✅ merged #N` comments, oldest first. The unary `+` keeps the planner on the partial
/// index `idx_history_merged`, so the comments are not read one by one.
pub(crate) const MERGED: &str = "SELECT h.task_id, t.project_id, h.ts FROM task_history h \
     JOIN tasks t ON t.id = h.task_id \
     WHERE h.comment LIKE '✅ merged #%' AND +h.action IN ('comment', 'move') ORDER BY h.id";
/// Every worker row whose card is in the row's own project (archived projects included,
/// so a card restarted twice counts twice).
pub(crate) const SLOTS: &str = "SELECT w.project_id, w.task_id, w.state = 'running', w.started, \
     w.ended FROM workers w JOIN tasks t ON t.id = w.task_id AND t.project_id = w.project_id \
     ORDER BY w.id";
/// The last move time of the cards that have a worker with no recorded end: the only
/// ones the statistics read it for.
pub(crate) const MOVED_AT: &str = "SELECT id, moved_at FROM tasks \
     WHERE id IN (SELECT task_id FROM workers WHERE ended IS NULL)";

/// Every history move, the `✅ merged #N` comments, the cards with a PR link and the last
/// move time of cards with an unended worker; and every worker row matched to its card.
pub fn load(conn: &Connection) -> Result<(Rows, Vec<Slot>)> {
    let mut rows = Rows::default();
    let mut st = conn.prepare(MOVES)?;
    rows.moves = st
        .query_map([], |r| {
            Ok(Move {
                task_id: r.get(0)?,
                project_id: r.get(1)?,
                ts: r.get(2)?,
                to_status: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut st = conn.prepare(MERGED)?;
    rows.merged = st
        .query_map([], |r| {
            Ok(Merged {
                task_id: r.get(0)?,
                project_id: r.get(1)?,
                ts: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut st = conn.prepare("SELECT DISTINCT task_id FROM task_links WHERE type = 'pr'")?;
    rows.pr_cards = st
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut st = conn.prepare(MOVED_AT)?;
    rows.moved_at = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut st = conn.prepare(SLOTS)?;
    let slots = st
        .query_map([], |r| {
            Ok(Slot {
                project_id: r.get(0)?,
                task_id: r.get(1)?,
                running: r.get(2)?,
                started: r.get(3)?,
                ended: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok((rows, slots))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::task_ops::{self, NewTask};
    use crate::store::testutil::temp_store;
    use crate::store::workers::{NewWorker, insert};

    #[test]
    fn loads_moves_merges_prs_and_matched_workers() {
        let (_d, s) = temp_store();
        s.write(|tx| {
            let a = task_ops::create(tx, &NewTask::new("a", "default"), "user")?;
            task_ops::move_to(tx, &a, "testing", "claude", None, None, None)?;
            task_ops::add_link(tx, &a, "pr", "https://github.com/o/r/pull/1")?;
            task_ops::comment(tx, &a, "✅ merged #1 (squash)", "agent:review")?;
            task_ops::comment(tx, &a, "not merged", "user")?;
            insert(
                tx,
                &NewWorker::claim(&a, "default", "2026-12-01T10:00:00+00:00"),
            )?;
            // A worker row of another project for the same card is not matched.
            tx.execute(
                "INSERT INTO projects (id, name, color, icon, sort_order, created_at) \
                 VALUES ('other', 'O', '#fff', '', 5, '2026-01-01T00:00:00+00:00')",
                [],
            )?;
            insert(
                tx,
                &NewWorker::claim(&a, "other", "2026-12-01T11:00:00+00:00"),
            )?;
            insert(
                tx,
                &NewWorker::claim("T-999", "default", "2026-12-01T11:00:00+00:00"),
            )
            .ok();
            Ok(())
        })
        .unwrap();
        let (rows, slots) = s.read(load).unwrap();
        assert_eq!(rows.moves.len(), 1);
        assert_eq!(rows.moves[0].to_status, "testing");
        assert_eq!(rows.merged.len(), 1);
        assert!(rows.pr_cards.contains("T-001"));
        // Its worker has no recorded end, so its last move time is read.
        assert!(rows.moved_at.contains_key("T-001"));
        assert_eq!(slots.len(), 1);
        assert!(slots[0].running);
        assert_eq!(slots[0].project_id, "default");
    }
}

#[cfg(test)]
#[path = "stats_rows_tests.rs"]
mod big_tests;
