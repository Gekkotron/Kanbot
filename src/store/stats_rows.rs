//! The raw facts the statistics page is computed from (docs/BEHAVIOR.md, A.3.3). Read-only.

use rusqlite::Connection;

use super::Result;
use super::workers;
use crate::domain::worker::WorkerState;
use crate::stats::{Merged, Move, Rows, Slot};

/// Every history move, the `✅ merged #N` comments, the cards with a PR link and each
/// card's last move time; and every worker row (archived projects included, so a card
/// restarted twice counts twice) whose card is in the row's own project.
pub fn load(conn: &Connection) -> Result<(Rows, Vec<Slot>)> {
    let mut rows = Rows::default();
    let mut st = conn.prepare(
        "SELECT h.task_id, t.project_id, h.ts, COALESCE(h.to_status, '') FROM task_history h \
         JOIN tasks t ON t.id = h.task_id WHERE h.action = 'move' ORDER BY h.id",
    )?;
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
    let mut st = conn.prepare(
        "SELECT h.task_id, t.project_id, h.ts FROM task_history h \
         JOIN tasks t ON t.id = h.task_id \
         WHERE h.action IN ('comment', 'move') AND h.comment LIKE '✅ merged #%' ORDER BY h.id",
    )?;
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
    let mut st = conn.prepare("SELECT id, project_id, moved_at FROM tasks")?;
    let cards: Vec<(String, String, String)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let project_of: std::collections::HashMap<&str, &str> = cards
        .iter()
        .map(|(id, pid, _)| (id.as_str(), pid.as_str()))
        .collect();
    let slots = workers::list(conn)?
        .into_iter()
        .filter(|w| project_of.get(w.task_id.as_str()) == Some(&w.project_id.as_str()))
        .map(|w| Slot {
            project_id: w.project_id,
            task_id: w.task_id,
            running: w.state == WorkerState::Running,
            started: w.started,
            ended: w.ended,
        })
        .collect();
    rows.moved_at = cards.into_iter().map(|(id, _, at)| (id, at)).collect();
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
        assert!(rows.moved_at.contains_key("T-001"));
        assert_eq!(slots.len(), 1);
        assert!(slots[0].running);
        assert_eq!(slots[0].project_id, "default");
    }
}
