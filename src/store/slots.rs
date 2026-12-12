//! Running workers as the board shows them (docs/BEHAVIOR.md, A.3.1): a card's current
//! worker, when it is running and its card still exists in that project and is not
//! finished.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::Connection;

use super::Result;
use crate::domain::provider::Provider;

/// A running worker with the details the board and `/api/agents` need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub task_id: String,
    pub project_id: String,
    pub title: String,
    pub label: String,
    pub branch: Option<String>,
    /// The worktree's directory name, never its full path.
    pub worktree: Option<String>,
    pub started: String,
    /// The CLI the worker runs on; NULL in the row means Claude.
    pub provider: Provider,
}

/// Running slots by card id, restricted to `project_ids` when given. Cards in done, uat or
/// cancelled are over even if nobody released their worker yet.
pub fn running_slots(
    conn: &Connection,
    project_ids: Option<&[String]>,
) -> Result<HashMap<String, Slot>> {
    let mut st = conn.prepare(
        "SELECT w.task_id, w.project_id, t.title, w.label, w.branch, w.worktree, w.started, w.provider \
         FROM workers w JOIN tasks t ON t.id = w.task_id \
         WHERE w.state = 'running' \
           AND w.id = (SELECT MAX(id) FROM workers w2 WHERE w2.task_id = w.task_id) \
           AND t.project_id = w.project_id \
           AND t.status NOT IN ('done', 'uat', 'cancelled') \
         ORDER BY w.id",
    )?;
    let rows = st.query_map([], |r| {
        let worktree: Option<String> = r.get(5)?;
        Ok(Slot {
            task_id: r.get(0)?,
            project_id: r.get(1)?,
            title: r.get(2)?,
            label: r.get(3)?,
            branch: r.get(4)?,
            worktree: worktree.as_deref().and_then(basename),
            started: r.get(6)?,
            provider: r
                .get::<_, Option<String>>(7)?
                .as_deref()
                .and_then(Provider::parse)
                .unwrap_or_default(),
        })
    })?;
    let mut out = HashMap::new();
    for row in rows {
        let slot = row?;
        if project_ids.is_none_or(|ids| ids.contains(&slot.project_id)) {
            out.insert(slot.task_id.clone(), slot);
        }
    }
    Ok(out)
}

fn basename(path: &str) -> Option<String> {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::task_ops::{self, NewTask};
    use crate::store::testutil::temp_store;
    use crate::store::workers::{self, NewWorker};

    #[test]
    fn only_running_current_workers_on_unfinished_cards() {
        let (_d, s) = temp_store();
        s.write(|tx| {
            for (title, status) in [("a", "analyst"), ("b", "done"), ("c", "analyst")] {
                let mut n = NewTask::new(title, "default");
                n.status = status.into();
                task_ops::create(tx, &n, "u")?;
            }
            for id in ["T-001", "T-002", "T-003"] {
                let mut w = NewWorker::claim(id, "default", "2026-12-08T10:00:00+00:00");
                w.worktree = Some("/some/dir/wt-1".into());
                w.branch = Some("feat/x".into());
                workers::insert(tx, &w)?;
            }
            // T-003's newest row is released, so it has no running worker
            let mut done = NewWorker::claim("T-003", "default", "2026-12-08T11:00:00+00:00");
            done.state = crate::domain::worker::WorkerState::Done;
            workers::insert(tx, &done)?;
            Ok(())
        })
        .unwrap();
        let slots = s.read(|c| running_slots(c, None)).unwrap();
        assert_eq!(slots.len(), 1);
        let a = &slots["T-001"];
        assert_eq!(a.worktree.as_deref(), Some("wt-1"));
        assert_eq!((a.title.as_str(), a.label.as_str()), ("a", "T-001"));
        let other = ["demo".to_string()];
        assert!(
            s.read(|c| running_slots(c, Some(&other)))
                .unwrap()
                .is_empty()
        );
    }
}
