//! Autopilot and review state that a built-in mechanism should have cleared, for
//! `kanbot doctor` (docs/BEHAVIOR.md, B.1.11). Read-only: each problem names the mechanism
//! that missed it, so the bug is easy to file, and repairs nothing.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::Connection;

use super::Problem;
use crate::autopilot::release::{IDLE_TESTING_GRACE_SECS, agent_is_waiting};
use crate::domain::time::parse_iso;
use crate::ext::cmd::{Cmd, CmdSpec};
use crate::review::flow::RUN_DEADLINE_SEC;
use crate::store::Store;

/// An in_progress card with no running worker is idle after this long without activity.
pub const IDLE_AFTER_SECS: i64 = 24 * 3600;
/// At most this many cards are named in one problem.
const LIST_MAX: usize = 10;
const PS_TIMEOUT: Duration = Duration::from_secs(5);

/// Every stale-state problem, in a fixed order. `cmd` only runs `ps` (to see whether a
/// review job's process is alive); `now` is the reference time.
pub fn problems(
    store: &Store,
    cmd: &dyn Cmd,
    now: DateTime<Utc>,
) -> crate::store::Result<Vec<Problem>> {
    let mut out = Vec::new();
    out.extend(store.read(|c| slot_held(c, now))?);
    let jobs = store.read(running_jobs)?;
    out.extend(review_jobs(&jobs, cmd, now));
    out.extend(store.read(stale_worktrees)?);
    out.extend(store.read(|c| idle_in_progress(c, now))?);
    Ok(out)
}

/// A card in `testing` without a PR is left to the sync this long after the grace period.
const TESTING_MARGIN_SECS: i64 = 120;

/// Running workers whose card is finished: they still count in the caps. A card in
/// `testing` without a PR link counts once its agent is idle or gone (no status row) and
/// the card moved there more than the release grace (plus a margin) ago.
fn slot_held(c: &Connection, now: DateTime<Utc>) -> crate::store::Result<Option<Problem>> {
    let mut items = strings(
        c,
        "SELECT w.task_id || ' (' || t.status || ')' FROM workers w \
         JOIN tasks t ON t.id = w.task_id \
         WHERE w.state = 'running' AND t.status IN ('done', 'uat', 'cancelled') \
         ORDER BY w.task_id, w.id",
    )?;
    let mut st = c.prepare(
        "SELECT w.task_id, t.moved_at, s.state FROM workers w \
         JOIN tasks t ON t.id = w.task_id \
         LEFT JOIN task_agent_status s ON s.task_id = w.task_id \
         WHERE w.state = 'running' AND t.status = 'testing' \
         AND NOT EXISTS (SELECT 1 FROM task_links l WHERE l.task_id = t.id \
                         AND l.type = 'pr' AND l.value != '') \
         ORDER BY w.task_id, w.id",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
        ))
    })?;
    let limit = IDLE_TESTING_GRACE_SECS + TESTING_MARGIN_SECS;
    for row in rows {
        let (id, moved_at, agent) = row?;
        let waited = parse_iso(&moved_at).is_some_and(|t| (now - t).num_seconds() >= limit);
        if waited && agent_is_waiting(agent.as_deref()) {
            items.push(format!("{id} (testing, no PR)"));
        }
    }
    Ok(problem(
        "worker-slot-held",
        &items,
        |n| format!("{n} still running on finished cards, each holding a slot"),
        plural(items.len(), "worker"),
        "should have been released by the sync's auto-release (release_finished, BEHAVIOR.md \
         A.1.6) on its next pass: check GET /api/autopilot/status for a sync that runs \
         without errors, else file a bug with these workers rows",
    ))
}

struct Job {
    task_id: String,
    pid: Option<i64>,
    proc_start: Option<String>,
    started_at: Option<String>,
}

fn running_jobs(c: &Connection) -> crate::store::Result<Vec<Job>> {
    let mut st = c.prepare(
        "SELECT task_id, pid, proc_start, started_at FROM command_jobs \
         WHERE state = 'running' ORDER BY task_id",
    )?;
    let rows = st.query_map([], |r| {
        Ok(Job {
            task_id: r.get(0)?,
            pid: r.get(1)?,
            proc_start: r.get(2)?,
            started_at: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Running review jobs whose process is gone (no pid, or the pid now has another start
/// time), and live ones past the runner's deadline.
fn review_jobs(jobs: &[Job], cmd: &dyn Cmd, now: DateTime<Utc>) -> Vec<Problem> {
    let mut gone = Vec::new();
    let mut overdue = Vec::new();
    for job in jobs {
        let pid = job.pid.and_then(|p| u32::try_from(p).ok());
        let alive = match (pid, job.proc_start.as_deref()) {
            (Some(pid), Some(want)) => proc_start(cmd, pid).as_deref() == Some(want),
            _ => false,
        };
        if !alive {
            let pid = job.pid.map_or("no pid".into(), |p| format!("pid {p}"));
            gone.push(format!("{} ({pid})", job.task_id));
            continue;
        }
        let ran = job
            .started_at
            .as_deref()
            .and_then(parse_iso)
            .map(|t| (now - t).num_seconds());
        if let Some(secs) = ran.filter(|s| *s as f64 > RUN_DEADLINE_SEC) {
            overdue.push(format!("{} ({})", job.task_id, hours_minutes(secs)));
        }
    }
    let mut out = Vec::new();
    out.extend(problem(
        "review-job-gone",
        &gone,
        |n| format!("{n} marked running whose process is gone"),
        plural(gone.len(), "review job"),
        "should have been finished by the review queue: its watcher ends a job when the \
         process exits, and restore at server start queues it again once (BEHAVIOR.md A.2.2); \
         file a bug with these command_jobs rows",
    ));
    out.extend(problem(
        "review-job-overdue",
        &overdue,
        |n| {
            format!(
                "{n} running longer than RUN_DEADLINE_SEC ({} s)",
                RUN_DEADLINE_SEC as i64
            )
        },
        plural(overdue.len(), "review job"),
        "should have been ended by the review runner's own deadline (RUN_DEADLINE_SEC, \
         BEHAVIOR.md A.2.3): look at the run's runner.log, then file a bug",
    ));
    out
}

/// `ps -o lstart= -p <pid>`, the same identity check the review queue uses.
fn proc_start(cmd: &dyn Cmd, pid: u32) -> Option<String> {
    let spec = CmdSpec::new("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .timeout(PS_TIMEOUT);
    let out = cmd.run(&spec).ok().filter(|o| o.success())?;
    let text = out.stdout.trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// Released workers whose worktree is still on disk while their card is done or archived,
/// and that cleanup did not keep on purpose (`closed`). One entry per worktree, from its
/// newest row.
fn stale_worktrees(c: &Connection) -> crate::store::Result<Option<Problem>> {
    let mut st = c.prepare(
        "SELECT w.task_id, w.worktree, w.worktree_cleanup, t.status, t.archived_at IS NOT NULL \
         FROM workers w JOIN tasks t ON t.id = w.task_id \
         WHERE w.worktree IS NOT NULL AND w.worktree != '' \
         ORDER BY w.id DESC",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, bool>(4)?,
        ))
    })?;
    let running: HashSet<String> = strings(
        c,
        "SELECT worktree FROM workers WHERE state = 'running' AND worktree IS NOT NULL",
    )?
    .into_iter()
    .collect();
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for row in rows {
        let (task, worktree, cleanup, status, archived) = row?;
        if !seen.insert(worktree.clone()) || running.contains(&worktree) {
            continue;
        }
        let finished = status == "done" || archived;
        if !finished || cleanup.as_deref() == Some("closed") || !Path::new(&worktree).exists() {
            continue;
        }
        let name = Path::new(&worktree)
            .file_name()
            .map_or(worktree.clone(), |n| n.to_string_lossy().into_owned());
        let card = if archived {
            format!("archived {status}")
        } else {
            status
        };
        let cleanup = cleanup.map_or("cleanup never ran".into(), |r| format!("cleanup {r}"));
        items.push((task, format!("{name} ({card}, {cleanup})")));
    }
    items.sort();
    let items: Vec<String> = items.into_iter().map(|(t, s)| format!("{t} {s}")).collect();
    Ok(problem(
        "stale-worktree",
        &items,
        |n| format!("{n} still on disk for done or archived cards"),
        plural(items.len(), "worktree"),
        "should have been removed by worktree cleanup (each sync pass, BEHAVIOR.md A.1.7): \
         check its comments on the card and GET /api/autopilot/status, else file a bug",
    ))
}

/// In_progress cards, not archived, with no running worker and no history row, move or
/// agent status for [`IDLE_AFTER_SECS`].
fn idle_in_progress(c: &Connection, now: DateTime<Utc>) -> crate::store::Result<Option<Problem>> {
    let mut st = c.prepare(
        "SELECT t.id, t.moved_at, \
           (SELECT MAX(ts) FROM task_history h WHERE h.task_id = t.id), \
           (SELECT updated_at FROM task_agent_status a WHERE a.task_id = t.id), \
           (SELECT state FROM workers w WHERE w.task_id = t.id ORDER BY id DESC LIMIT 1) \
         FROM tasks t \
         WHERE t.status = 'in_progress' AND t.archived_at IS NULL \
           AND NOT EXISTS (SELECT 1 FROM workers w \
                           WHERE w.task_id = t.id AND w.state = 'running') \
         ORDER BY t.id",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            [
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ],
            r.get::<_, Option<String>>(4)?,
        ))
    })?;
    let mut items = Vec::new();
    for row in rows {
        let (id, times, worker) = row?;
        let last = times.iter().flatten().filter_map(|t| parse_iso(t)).max();
        let idle = last.map(|t| (now - t).num_seconds());
        if idle.is_some_and(|s| s < IDLE_AFTER_SECS) {
            continue;
        }
        let worker = worker.map_or("never had a worker".into(), |s| {
            format!("worker released {s}")
        });
        let idle = idle.map_or("no activity recorded".into(), |s| {
            format!("idle {} h", s / 3600)
        });
        items.push(format!("{id} ({worker}, {idle})"));
    }
    Ok(problem(
        "idle-in-progress",
        &items,
        |n| {
            format!(
                "{n} in in_progress with no running worker and no activity for {} h",
                IDLE_AFTER_SECS / 3600
            )
        },
        plural(items.len(), "card"),
        "should have been caught by the sync's re-open (a released worker whose card is back \
         at work runs again, BEHAVIOR.md A.1.6) or the gone-worker check (a lost worker \
         blocks its card, A.1.8 step 5); a card moved to in_progress by hand has neither: \
         move it to approved or blocked, and file a bug if a worker had it",
    ))
}

/// One problem listing `items` (at most [`LIST_MAX`]), or none when there are none.
fn problem(
    id: &str,
    items: &[String],
    what: impl FnOnce(String) -> String,
    counted: String,
    fix: &str,
) -> Option<Problem> {
    if items.is_empty() {
        return None;
    }
    let mut list = items[..items.len().min(LIST_MAX)].join(", ");
    if items.len() > LIST_MAX {
        list.push_str(&format!(" and {} more", items.len() - LIST_MAX));
    }
    Some(Problem {
        id: id.into(),
        what: format!("{}: {list}", what(counted)),
        fix: fix.into(),
    })
}

/// `1 card`, `2 cards`.
fn plural(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// `7300` -> `2 h 1 min`.
fn hours_minutes(secs: i64) -> String {
    format!("{} h {} min", secs / 3600, secs % 3600 / 60)
}

fn strings(c: &Connection, sql: &str) -> crate::store::Result<Vec<String>> {
    let mut st = c.prepare(sql)?;
    let rows = st.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
#[path = "maintenance_stale_tests.rs"]
mod tests;
