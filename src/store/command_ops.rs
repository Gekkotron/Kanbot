//! Writes of the review job queue and its dedupe tables (docs/BEHAVIOR.md, A.2.1, A.2.2 and
//! B.1.1): `command_jobs`, `command_runs` and `rule_firings`. [`super::jobs`] reads the queue
//! for the board; the queue logic itself lives in `review::queue`.

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::Result;
use crate::domain::time::now_iso;

/// A `command_jobs` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRow {
    pub task_id: String,
    pub running: bool,
    pub rule_name: String,
    pub ctx: String,
    pub pid: Option<i64>,
    pub proc_start: Option<String>,
    pub queued_at: String,
    pub started_at: Option<String>,
}

const COLUMNS: &str = "task_id, state, rule_name, ctx, pid, proc_start, queued_at, started_at";

fn from_row(r: &Row) -> rusqlite::Result<JobRow> {
    Ok(JobRow {
        task_id: r.get(0)?,
        running: r.get::<_, String>(1)? == "running",
        rule_name: r.get(2)?,
        ctx: r.get(3)?,
        pid: r.get(4)?,
        proc_start: r.get(5)?,
        queued_at: r.get(6)?,
        started_at: r.get(7)?,
    })
}

/// Every job under `key`: running first, then the queue in insertion order.
pub fn list_jobs(conn: &Connection, key: &str) -> Result<Vec<JobRow>> {
    let mut st = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM command_jobs WHERE rule_key=?1 \
         ORDER BY CASE state WHEN 'running' THEN 0 ELSE 1 END, queued_at, rowid"
    ))?;
    let rows = st.query_map([key], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get_job(conn: &Connection, key: &str, task_id: &str) -> Result<Option<JobRow>> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM command_jobs WHERE rule_key=?1 AND task_id=?2"),
            [key, task_id],
            from_row,
        )
        .optional()?)
}

/// A new queued job.
pub fn insert_queued(
    conn: &Connection,
    key: &str,
    task_id: &str,
    rule_name: &str,
    ctx: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO command_jobs (rule_key, task_id, state, rule_name, ctx, queued_at) \
         VALUES (?1, ?2, 'queued', ?3, ?4, ?5)",
        params![key, task_id, rule_name, ctx, now_iso()],
    )?;
    Ok(())
}

/// A new job that starts right away.
pub fn insert_running(
    conn: &Connection,
    key: &str,
    task_id: &str,
    rule_name: &str,
    ctx: &str,
) -> Result<()> {
    let now = now_iso();
    conn.execute(
        "INSERT INTO command_jobs (rule_key, task_id, state, rule_name, ctx, queued_at, started_at) \
         VALUES (?1, ?2, 'running', ?3, ?4, ?5, ?5)",
        params![key, task_id, rule_name, ctx, now],
    )?;
    Ok(())
}

/// A queued job starts: it keeps its place in the history of the queue (`queued_at`).
pub fn mark_running(conn: &Connection, key: &str, task_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE command_jobs SET state='running', started_at=?3 WHERE rule_key=?1 AND task_id=?2",
        params![key, task_id, now_iso()],
    )?;
    Ok(())
}

/// Record the process of a running job.
pub fn set_process(
    conn: &Connection,
    key: &str,
    task_id: &str,
    pid: i64,
    proc_start: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE command_jobs SET pid=?3, proc_start=?4 WHERE rule_key=?1 AND task_id=?2",
        params![key, task_id, pid, proc_start],
    )?;
    Ok(())
}

pub fn delete_job(conn: &Connection, key: &str, task_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM command_jobs WHERE rule_key=?1 AND task_id=?2",
        [key, task_id],
    )?;
    Ok(())
}

/// How many times the job was started for the card.
pub fn runs(conn: &Connection, key: &str, task_id: &str) -> Result<i64> {
    Ok(conn
        .query_row(
            "SELECT runs FROM command_runs WHERE rule_key=?1 AND task_id=?2",
            [key, task_id],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

/// Add `delta` to the run counter (never below 0); a positive delta stamps the start.
pub fn bump_runs(conn: &Connection, key: &str, task_id: &str, delta: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO command_runs (rule_key, task_id, runs, last_started_at) \
         VALUES (?1, ?2, MAX(0, ?3), ?4) \
         ON CONFLICT(rule_key, task_id) DO UPDATE SET \
           runs = MAX(0, runs + ?3), \
           last_started_at = CASE WHEN ?3 > 0 THEN excluded.last_started_at ELSE last_started_at END",
        params![key, task_id, delta, now_iso()],
    )?;
    Ok(())
}

/// Forget the run counter of the card, so the run budget starts again.
pub fn reset_runs(conn: &Connection, key: &str, task_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM command_runs WHERE rule_key=?1 AND task_id=?2",
        [key, task_id],
    )?;
    Ok(())
}

/// Put a job back in the queue: queued again at `queued_at`, with no process, and `ctx`.
pub fn requeue(
    conn: &Connection,
    key: &str,
    task_id: &str,
    ctx: &str,
    queued_at: &str,
) -> Result<()> {
    conn.execute(
        "UPDATE command_jobs SET state='queued', pid=NULL, proc_start=NULL, started_at=NULL, \
         ctx=?3, queued_at=?4 WHERE rule_key=?1 AND task_id=?2",
        params![key, task_id, ctx, queued_at],
    )?;
    Ok(())
}

/// Remember how the last run ended.
pub fn set_rc(conn: &Connection, key: &str, task_id: &str, rc: Option<i32>) -> Result<()> {
    conn.execute(
        "UPDATE command_runs SET last_rc=?3 WHERE rule_key=?1 AND task_id=?2",
        params![key, task_id, rc],
    )?;
    Ok(())
}

/// Remember the reviewer the last run was started with (`reviewer` in its ctx); `None` when
/// it followed the settings. Kept until the run counter is reset.
pub fn set_reviewer(
    conn: &Connection,
    key: &str,
    task_id: &str,
    reviewer: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE command_runs SET last_reviewer=?3 WHERE rule_key=?1 AND task_id=?2",
        params![key, task_id, reviewer],
    )?;
    Ok(())
}

/// The reviewer the card's last run was started with, when one was chosen for it.
pub fn last_reviewer(conn: &Connection, key: &str, task_id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT last_reviewer FROM command_runs WHERE rule_key=?1 AND task_id=?2",
            [key, task_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten())
}

/// When `key` acted on the card in episode `anchor`, if it did.
pub fn last_fired(
    conn: &Connection,
    key: &str,
    task_id: &str,
    anchor: &str,
) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT fired_at FROM rule_firings WHERE rule_key=?1 AND task_id=?2 AND anchor=?3",
            [key, task_id, anchor],
            |r| r.get(0),
        )
        .optional()?)
}

pub fn record_firing(conn: &Connection, key: &str, task_id: &str, anchor: &str) -> Result<()> {
    record_firing_at(conn, key, task_id, anchor, &now_iso())
}

/// [`record_firing`] with the time it fired, to put back a row as it was.
pub fn record_firing_at(
    conn: &Connection,
    key: &str,
    task_id: &str,
    anchor: &str,
    at: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO rule_firings (rule_key, task_id, anchor, fired_at) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(rule_key, task_id, anchor) DO UPDATE SET fired_at=excluded.fired_at",
        params![key, task_id, anchor, at],
    )?;
    Ok(())
}

/// Every `(task_id, anchor, fired_at)` recorded under `key`, oldest first; `task_id` limits
/// it to one card.
pub fn firings(
    conn: &Connection,
    key: &str,
    task_id: Option<&str>,
) -> Result<Vec<(String, String, String)>> {
    let mut stmt = conn.prepare(
        "SELECT task_id, anchor, fired_at FROM rule_firings WHERE rule_key=?1 \
         AND (?2 IS NULL OR task_id=?2) ORDER BY fired_at, task_id, anchor",
    )?;
    let rows = stmt.query_map(params![key, task_id], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Forget the episode `key` recorded on the card at `anchor`.
pub fn forget_firing(conn: &Connection, key: &str, task_id: &str, anchor: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM rule_firings WHERE rule_key=?1 AND task_id=?2 AND anchor=?3",
        params![key, task_id, anchor],
    )?;
    Ok(())
}

/// Forget every episode `key` recorded on the card, except `keep`.
pub fn clear_firings(
    conn: &Connection,
    key: &str,
    task_id: &str,
    keep: Option<&str>,
) -> Result<()> {
    conn.execute(
        "DELETE FROM rule_firings WHERE rule_key=?1 AND task_id=?2 AND anchor IS NOT ?3",
        params![key, task_id, keep],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::{add_task, temp_store};

    const KEY: &str = "builtin:review";

    #[test]
    fn jobs_list_running_first_then_the_queue_in_order() {
        let (_d, s) = temp_store();
        for id in ["T-1", "T-2", "T-3"] {
            add_task(&s, id);
        }
        s.write(|tx| {
            insert_queued(tx, KEY, "T-2", "review", "{}")?;
            insert_queued(tx, KEY, "T-1", "review", "{}")?;
            insert_running(tx, KEY, "T-3", "review", "{}")?;
            Ok(())
        })
        .unwrap();
        let order: Vec<String> = s
            .read(|c| Ok(list_jobs(c, KEY)?.into_iter().map(|j| j.task_id).collect()))
            .unwrap();
        assert_eq!(order, ["T-3", "T-2", "T-1"]);
        s.write(|tx| {
            mark_running(tx, KEY, "T-2")?;
            set_process(tx, KEY, "T-2", 77, Some("Mon Dec  8 10:00:00 2026"))
        })
        .unwrap();
        let job = s.read(|c| get_job(c, KEY, "T-2")).unwrap().unwrap();
        assert!(job.running && job.started_at.is_some());
        assert_eq!(job.pid, Some(77));
        s.write(|tx| delete_job(tx, KEY, "T-2")).unwrap();
        assert!(s.read(|c| get_job(c, KEY, "T-2")).unwrap().is_none());
    }

    #[test]
    fn the_last_runs_reviewer_is_kept_until_the_counter_is_reset() {
        let (_d, s) = temp_store();
        add_task(&s, "T-1");
        let last = || s.read(|c| last_reviewer(c, KEY, "T-1")).unwrap();
        assert_eq!(last(), None, "no row yet");
        s.write(|tx| {
            bump_runs(tx, KEY, "T-1", 1)?;
            set_reviewer(tx, KEY, "T-1", Some("claude"))
        })
        .unwrap();
        assert_eq!(last().as_deref(), Some("claude"));
        s.write(|tx| set_reviewer(tx, KEY, "T-1", None)).unwrap();
        assert_eq!(last(), None, "a run that followed the settings");
        s.write(|tx| {
            set_reviewer(tx, KEY, "T-1", Some("groq"))?;
            reset_runs(tx, KEY, "T-1")
        })
        .unwrap();
        assert_eq!(last(), None, "a reset forgets it");
    }

    #[test]
    fn run_counter_never_goes_below_zero_and_keeps_the_rc() {
        let (_d, s) = temp_store();
        add_task(&s, "T-1");
        let runs_now = || s.read(|c| runs(c, KEY, "T-1")).unwrap();
        assert_eq!(runs_now(), 0);
        s.write(|tx| bump_runs(tx, KEY, "T-1", -1)).unwrap();
        assert_eq!(runs_now(), 0);
        s.write(|tx| {
            bump_runs(tx, KEY, "T-1", 1)?;
            bump_runs(tx, KEY, "T-1", 1)?;
            bump_runs(tx, KEY, "T-1", -1)?;
            set_rc(tx, KEY, "T-1", Some(75))
        })
        .unwrap();
        assert_eq!(runs_now(), 1);
        let rc: Option<i64> = s
            .read(|c| Ok(c.query_row("SELECT last_rc FROM command_runs", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(rc, Some(75));
    }

    #[test]
    fn firings_dedupe_by_anchor() {
        let (_d, s) = temp_store();
        add_task(&s, "T-1");
        let fired = |a: &str| {
            s.read(|c| last_fired(c, "builtin:review-auto", "T-1", a))
                .unwrap()
        };
        assert!(fired("2026-12-01T00:00:00+00:00").is_none());
        s.write(|tx| {
            record_firing(
                tx,
                "builtin:review-auto",
                "T-1",
                "2026-12-01T00:00:00+00:00",
            )
        })
        .unwrap();
        s.write(|tx| {
            record_firing(
                tx,
                "builtin:review-auto",
                "T-1",
                "2026-12-01T00:00:00+00:00",
            )
        })
        .unwrap();
        assert!(fired("2026-12-01T00:00:00+00:00").is_some());
        assert!(fired("2026-12-02T00:00:00+00:00").is_none());
    }

    #[test]
    fn clear_firings_keeps_one_anchor_or_none() {
        let (_d, s) = temp_store();
        add_task(&s, "T-1");
        add_task(&s, "T-2");
        let k = "builtin:review-ci-red";
        for (t, a) in [("T-1", "a"), ("T-1", "b"), ("T-2", "a")] {
            s.write(|tx| record_firing(tx, k, t, a)).unwrap();
        }
        let fired = |t: &str, a: &str| s.read(|c| last_fired(c, k, t, a)).unwrap().is_some();
        s.write(|tx| clear_firings(tx, k, "T-1", Some("b")))
            .unwrap();
        assert!(!fired("T-1", "a"));
        assert!(fired("T-1", "b"));
        s.write(|tx| clear_firings(tx, k, "T-1", None)).unwrap();
        assert!(!fired("T-1", "b"));
        assert!(fired("T-2", "a"));
        s.write(|tx| forget_firing(tx, k, "T-2", "a")).unwrap();
        assert!(!fired("T-2", "a"));
    }
}
