//! The `worker_sync` table: the sync pass's memo, one row per card (docs/BEHAVIOR.md,
//! A.1.5).

use rusqlite::{Connection, OptionalExtension, params};

use super::Result;

/// What the sync remembers about one card between passes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncMemo {
    pub task_id: String,
    /// sha1 of the agent status last pushed to the board.
    pub pushed: Option<String>,
    pub pushed_at: Option<String>,
    /// Key of the question the worker is waiting on.
    pub q_key: Option<String>,
    pub q_at: Option<String>,
    /// History ids of comments already relayed to the worker.
    pub relayed: Vec<i64>,
    pub delivered: bool,
    pub last_state: Option<String>,
    pub pr_url: Option<String>,
    pub pr_number: Option<i64>,
    pub ci: Option<String>,
    /// Kind of the transient API error the worker was last resumed after (`sleep`,
    /// `overloaded`...); cleared once it finishes a turn normally.
    pub resumed: Option<String>,
    /// When the board's GitHub account was last found unable to see the card's repository
    /// (the PR lookup then runs hourly); cleared by a lookup that works.
    pub pr_denied: Option<String>,
}

/// A card's memo, if it has one.
pub fn get(conn: &Connection, task_id: &str) -> Result<Option<SyncMemo>> {
    let row = conn
        .query_row(
            "SELECT task_id, pushed, pushed_at, q_key, q_at, relayed, delivered, last_state, \
             pr_url, pr_number, ci, resumed, pr_denied FROM worker_sync WHERE task_id=?1",
            [task_id],
            |r| {
                Ok((
                    SyncMemo {
                        task_id: r.get(0)?,
                        pushed: r.get(1)?,
                        pushed_at: r.get(2)?,
                        q_key: r.get(3)?,
                        q_at: r.get(4)?,
                        relayed: Vec::new(),
                        delivered: r.get::<_, i64>(6)? != 0,
                        last_state: r.get(7)?,
                        pr_url: r.get(8)?,
                        pr_number: r.get(9)?,
                        ci: r.get(10)?,
                        resumed: r.get(11)?,
                        pr_denied: r.get(12)?,
                    },
                    r.get::<_, String>(5)?,
                ))
            },
        )
        .optional()?;
    let Some((mut memo, relayed)) = row else {
        return Ok(None);
    };
    memo.relayed = serde_json::from_str(&relayed)?;
    Ok(Some(memo))
}

/// Insert or replace a card's memo.
pub fn put(conn: &Connection, m: &SyncMemo) -> Result<()> {
    upsert(conn, m, true)
}

/// Insert a memo unless the card already has one; returns whether it was inserted.
pub fn insert_if_absent(conn: &Connection, m: &SyncMemo) -> Result<bool> {
    let before = conn.total_changes();
    upsert(conn, m, false)?;
    Ok(conn.total_changes() > before)
}

/// Forget a card's memo.
pub fn delete(conn: &Connection, task_id: &str) -> Result<()> {
    conn.execute("DELETE FROM worker_sync WHERE task_id=?1", [task_id])?;
    Ok(())
}

fn upsert(conn: &Connection, m: &SyncMemo, replace: bool) -> Result<()> {
    let verb = if replace {
        "INSERT OR REPLACE"
    } else {
        "INSERT OR IGNORE"
    };
    conn.execute(
        &format!(
            "{verb} INTO worker_sync (task_id, pushed, pushed_at, q_key, q_at, relayed, \
             delivered, last_state, pr_url, pr_number, ci, resumed, pr_denied) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"
        ),
        params![
            m.task_id,
            m.pushed,
            m.pushed_at,
            m.q_key,
            m.q_at,
            serde_json::to_string(&m.relayed)?,
            i64::from(m.delivered),
            m.last_state,
            m.pr_url,
            m.pr_number,
            m.ci,
            m.resumed,
            m.pr_denied,
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::{add_task, temp_store};

    fn memo() -> SyncMemo {
        SyncMemo {
            task_id: "T-001".into(),
            pushed: Some("abc".into()),
            relayed: vec![3, 9],
            delivered: true,
            pr_number: Some(12),
            resumed: Some("sleep".into()),
            pr_denied: Some("2026-12-10T10:00:00+00:00".into()),
            ..Default::default()
        }
    }

    #[test]
    fn put_get_round_trip() {
        let (_dir, store) = temp_store();
        add_task(&store, "T-001");
        store.write(|tx| put(tx, &memo())).unwrap();
        assert_eq!(store.read(|c| get(c, "T-001")).unwrap(), Some(memo()));
        let mut changed = memo();
        changed.relayed.clear();
        store.write(|tx| put(tx, &changed)).unwrap();
        assert_eq!(store.read(|c| get(c, "T-001")).unwrap(), Some(changed));
        store.write(|tx| delete(tx, "T-001")).unwrap();
        assert_eq!(store.read(|c| get(c, "T-001")).unwrap(), None);
    }

    #[test]
    fn insert_if_absent_keeps_the_existing_memo() {
        let (_dir, store) = temp_store();
        add_task(&store, "T-001");
        assert!(store.write(|tx| insert_if_absent(tx, &memo())).unwrap());
        let other = SyncMemo {
            task_id: "T-001".into(),
            ..Default::default()
        };
        assert!(!store.write(|tx| insert_if_absent(tx, &other)).unwrap());
        assert_eq!(store.read(|c| get(c, "T-001")).unwrap(), Some(memo()));
    }
}
