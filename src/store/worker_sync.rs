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
    /// History ids of the human comments that have not reached a worker yet, oldest first
    /// (the intake queues them; the relay or a comment wake hands them over).
    pub waiting: Vec<i64>,
    /// Why the waiting comments wait, as last said on the card (`⏳ queued: ...`), so the
    /// same reason is said once.
    pub waiting_note: Option<String>,
}

/// A card's memo, if it has one.
pub fn get(conn: &Connection, task_id: &str) -> Result<Option<SyncMemo>> {
    let row = conn
        .query_row(
            "SELECT task_id, pushed, pushed_at, q_key, q_at, relayed, delivered, last_state, \
             pr_url, pr_number, ci, resumed, pr_denied, waiting, waiting_note \
             FROM worker_sync WHERE task_id=?1",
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
                        waiting: Vec::new(),
                        waiting_note: r.get(14)?,
                    },
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(13)?,
                ))
            },
        )
        .optional()?;
    let Some((mut memo, relayed, waiting)) = row else {
        return Ok(None);
    };
    memo.relayed = serde_json::from_str(&relayed)?;
    memo.waiting = serde_json::from_str(&waiting)?;
    Ok(Some(memo))
}

/// The cards with human comments waiting for a worker, by card id.
pub fn with_waiting(conn: &Connection) -> Result<Vec<String>> {
    let mut st = conn.prepare(
        "SELECT task_id FROM worker_sync WHERE waiting NOT IN ('', '[]') ORDER BY task_id",
    )?;
    let ids = st
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

/// Change a card's memo in place (a card without one starts from an empty memo).
pub fn update(conn: &Connection, task_id: &str, change: impl FnOnce(&mut SyncMemo)) -> Result<()> {
    let mut memo = get(conn, task_id)?.unwrap_or_else(|| SyncMemo {
        task_id: task_id.into(),
        ..Default::default()
    });
    change(&mut memo);
    put(conn, &memo)
}

/// Insert or replace a card's memo.
pub fn put(conn: &Connection, m: &SyncMemo) -> Result<()> {
    upsert(conn, m, true)
}

/// Save `mine`, a change of `base`, a memo read in an earlier transaction. The comment ids
/// another writer added to or removed from `waiting` and `relayed` since `base` (the intake
/// queues comments, a comment wake hands them over) are kept, and so is its `waiting_note`
/// unless `mine` changed it: only this writer's own changes to them apply (T-612).
pub fn put_merged(conn: &Connection, base: &SyncMemo, mine: &SyncMemo) -> Result<()> {
    let Some(now) = get(conn, &mine.task_id)? else {
        return put(conn, mine);
    };
    let mut m = mine.clone();
    m.waiting = merge_ids(&base.waiting, &mine.waiting, &now.waiting);
    m.relayed = merge_ids(&base.relayed, &mine.relayed, &now.relayed);
    if mine.waiting_note == base.waiting_note {
        m.waiting_note = now.waiting_note;
    }
    put(conn, &m)
}

/// `now` without the ids `mine` dropped from `base`, then the ids `mine` added to it.
fn merge_ids(base: &[i64], mine: &[i64], now: &[i64]) -> Vec<i64> {
    let dropped = |id: &i64| base.contains(id) && !mine.contains(id);
    let mut out: Vec<i64> = now.iter().copied().filter(|id| !dropped(id)).collect();
    for id in mine {
        if !base.contains(id) && !out.contains(id) {
            out.push(*id);
        }
    }
    out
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
             delivered, last_state, pr_url, pr_number, ci, resumed, pr_denied, waiting, \
             waiting_note) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)"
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
            serde_json::to_string(&m.waiting)?,
            m.waiting_note,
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
            waiting: vec![11, 12],
            waiting_note: Some("worker caps full".into()),
            ..Default::default()
        }
    }

    #[test]
    fn cards_with_waiting_comments_are_listed() {
        let (_dir, store) = temp_store();
        add_task(&store, "T-001");
        add_task(&store, "T-002");
        store.write(|tx| put(tx, &memo())).unwrap();
        store
            .write(|tx| update(tx, "T-002", |m| m.pushed = Some("x".into())))
            .unwrap();
        assert_eq!(store.read(with_waiting).unwrap(), ["T-001"]);
        store
            .write(|tx| update(tx, "T-001", |m| m.waiting.clear()))
            .unwrap();
        assert!(store.read(with_waiting).unwrap().is_empty());
        let kept = store.read(|c| get(c, "T-001")).unwrap().unwrap();
        assert_eq!(kept.relayed, [3, 9], "update keeps the other fields");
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
    fn put_merged_keeps_what_another_writer_changed_meanwhile() {
        let (_dir, store) = temp_store();
        add_task(&store, "T-001");
        let base = memo(); // waiting [11, 12], relayed [3, 9]
        store.write(|tx| put(tx, &base)).unwrap();
        // the sync relays 11 and saves later
        let mut mine = base.clone();
        mine.waiting = vec![12];
        mine.relayed = vec![3, 9, 11];
        mine.pushed = Some("new".into());
        // meanwhile a comment wake hands 12 over and the intake queues 15
        store
            .write(|tx| {
                update(tx, "T-001", |m| {
                    m.waiting = vec![11, 15];
                    m.relayed.push(12);
                    m.waiting_note = None;
                })
            })
            .unwrap();

        store.write(|tx| put_merged(tx, &base, &mine)).unwrap();

        let got = store.read(|c| get(c, "T-001")).unwrap().unwrap();
        assert_eq!(got.waiting, [15], "12 is not handed over twice, 15 is kept");
        assert_eq!(got.relayed, [3, 9, 12, 11]);
        assert_eq!(got.waiting_note, None, "the wake's note is kept");
        assert_eq!(got.pushed.as_deref(), Some("new"), "the rest is the sync's");
    }

    #[test]
    fn put_merged_without_a_change_meanwhile_is_put() {
        let (_dir, store) = temp_store();
        add_task(&store, "T-001");
        let base = SyncMemo {
            task_id: "T-001".into(),
            ..Default::default()
        };
        let mut mine = memo();
        mine.waiting = vec![12, 11];
        // no memo stored yet
        store.write(|tx| put_merged(tx, &base, &mine)).unwrap();
        assert_eq!(store.read(|c| get(c, "T-001")).unwrap(), Some(mine.clone()));
        // stored and unchanged since base
        let base = mine.clone();
        mine.waiting = vec![11];
        mine.relayed = vec![3, 9, 12];
        mine.waiting_note = None;
        store.write(|tx| put_merged(tx, &base, &mine)).unwrap();
        assert_eq!(store.read(|c| get(c, "T-001")).unwrap(), Some(mine));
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
