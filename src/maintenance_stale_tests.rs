//! Stale autopilot and review state, on throwaway databases seeded with each case.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};

use super::*;
use crate::ext::cmd::CmdOutput;
use crate::ext::fake::FakeCmd;
use crate::maintenance::doctor_with;
use crate::store::{DefaultProject, OpenMode, Store};

fn new_db() -> (tempfile::TempDir, PathBuf, Store) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.db");
    let store = Store::open_with(&path, OpenMode::Create, &DefaultProject::default()).unwrap();
    (dir, path, store)
}

fn exec(store: &Store, sql: &str) {
    store
        .write(|tx| {
            tx.execute_batch(sql)?;
            Ok(())
        })
        .unwrap();
}

fn now() -> DateTime<Utc> {
    "2026-12-09T12:00:00+00:00".parse().unwrap()
}

fn ago(secs: i64) -> String {
    (now() - Duration::seconds(secs)).to_rfc3339()
}

/// A card in `status`, last moved `moved` seconds ago, archived when `archived`.
fn card(store: &Store, id: &str, status: &str, moved: i64, archived: bool) {
    let archived_at = if archived {
        format!("'{}'", ago(moved))
    } else {
        "NULL".into()
    };
    exec(
        store,
        &format!(
            "INSERT INTO tasks (id, title, created_at, moved_at, project_id, status, archived_at) \
             VALUES ('{id}', 'title {id}', '{t}', '{t}', 'default', '{status}', {archived_at});",
            t = ago(moved)
        ),
    );
}

fn worker(store: &Store, task: &str, state: &str, worktree: Option<&Path>, cleanup: Option<&str>) {
    let q = |v: Option<String>| v.map_or("NULL".into(), |v| format!("'{v}'"));
    exec(
        store,
        &format!(
            "INSERT INTO workers (task_id, project_id, label, worktree, state, started, \
             worktree_cleanup) VALUES ('{task}', 'default', '{task}', {}, '{state}', '{}', {});",
            q(worktree.map(|p| p.display().to_string())),
            ago(3 * 3600),
            q(cleanup.map(str::to_string)),
        ),
    );
}

fn ids(problems: &[Problem]) -> Vec<&str> {
    problems.iter().map(|p| p.id.as_str()).collect()
}

fn find<'a>(problems: &'a [Problem], id: &str) -> &'a Problem {
    problems
        .iter()
        .find(|p| p.id == id)
        .unwrap_or_else(|| panic!("no {id} in {problems:?}"))
}

#[test]
fn nothing_stale_on_a_healthy_board() {
    let (_d, _p, store) = new_db();
    card(&store, "T-001", "in_progress", 60, false);
    worker(&store, "T-001", "running", None, None);
    card(&store, "T-002", "done", 3600, false);
    worker(&store, "T-002", "done", None, Some("deleted"));
    let fake = FakeCmd::new();
    assert!(problems(&store, &fake, now()).unwrap().is_empty());
    assert!(fake.calls().is_empty());
}

#[test]
fn running_workers_on_finished_cards_hold_a_slot() {
    let (_d, _p, store) = new_db();
    for (id, status) in [
        ("T-001", "done"),
        ("T-002", "cancelled"),
        ("T-003", "uat"),
        ("T-004", "in_progress"),
    ] {
        card(&store, id, status, 60, false);
        worker(&store, id, "running", None, None);
    }
    // A released row on a done card holds nothing.
    card(&store, "T-005", "done", 60, false);
    worker(&store, "T-005", "done", None, None);
    let out = problems(&store, &FakeCmd::new(), now()).unwrap();
    assert_eq!(ids(&out), ["worker-slot-held"]);
    let p = &out[0];
    assert_eq!(
        p.what,
        "3 workers still running on finished cards, each holding a slot: \
         T-001 (done), T-002 (cancelled), T-003 (uat)"
    );
    assert!(
        p.fix
            .starts_with("should have been released by the sync's auto-release")
    );
}

#[test]
fn an_idle_worker_on_a_testing_card_without_a_pr_holds_a_slot() {
    let (_d, _p, store) = new_db();
    let cases = [
        // (id, moved secs ago, agent state, pr link)
        ("T-001", 3600, Some("idle"), false),    // flagged
        ("T-002", 3600, None, false),            // flagged: no status row is gone
        ("T-003", 3600, Some("gone"), false),    // flagged
        ("T-004", 3600, Some("working"), false), // still working
        ("T-005", 300, Some("idle"), false),     // within the grace
        ("T-006", 3600, Some("idle"), true),     // has a PR: the sync releases it
    ];
    for (id, moved, agent, pr) in cases {
        card(&store, id, "testing", moved, false);
        worker(&store, id, "running", None, None);
        if let Some(state) = agent {
            exec(
                &store,
                &format!(
                    "INSERT INTO task_agent_status (task_id, state, source, updated_at) \
                     VALUES ('{id}', '{state}', 'agent:kanban-sync', '{}');",
                    ago(60)
                ),
            );
        }
        if pr {
            exec(
                &store,
                &format!("INSERT INTO task_links VALUES ('{id}', 'pr', 'https://x/pull/1');"),
            );
        }
    }
    let out = problems(&store, &FakeCmd::new(), now()).unwrap();
    assert_eq!(ids(&out), ["worker-slot-held"]);
    assert_eq!(
        out[0].what,
        "3 workers still running on finished cards, each holding a slot: \
         T-001 (testing, no PR), T-002 (testing, no PR), T-003 (testing, no PR)"
    );
}

#[test]
fn review_jobs_whose_process_is_gone_or_overdue() {
    let (_d, _p, store) = new_db();
    for id in ["T-001", "T-002", "T-003", "T-004", "T-005"] {
        card(&store, id, "testing", 60, false);
    }
    let job = |task: &str, state: &str, pid: &str, start: &str, started: i64| {
        format!(
            "INSERT INTO command_jobs (rule_key, task_id, state, rule_name, ctx, pid, \
             proc_start, queued_at, started_at) VALUES ('builtin:review', '{task}', '{state}', \
             'review', '{{}}', {pid}, {start}, '{q}', '{s}');",
            q = ago(started + 5),
            s = ago(started)
        )
    };
    let sql = [
        // alive and young: fine
        job("T-001", "running", "111", "'Mon Dec  8 10:00:00 2026'", 600),
        // the pid answers with another start time: a reused pid
        job("T-002", "running", "222", "'Mon Dec  8 10:00:00 2026'", 600),
        // no pid recorded at all
        job("T-003", "running", "NULL", "NULL", 600),
        // alive, but past RUN_DEADLINE_SEC
        job(
            "T-004",
            "running",
            "444",
            "'Mon Dec  8 09:00:00 2026'",
            7300,
        ),
        // queued jobs are not looked at
        job("T-005", "queued", "NULL", "NULL", 99_999),
    ];
    exec(&store, &sql.concat());
    let fake = FakeCmd::new();
    fake.on(
        "ps -o lstart= -p 111",
        CmdOutput::ok("Mon Dec  8 10:00:00 2026\n"),
    );
    fake.on(
        "ps -o lstart= -p 222",
        CmdOutput::ok("Tue Dec  9 11:00:00 2026\n"),
    );
    fake.on(
        "ps -o lstart= -p 444",
        CmdOutput::ok("Mon Dec  8 09:00:00 2026\n"),
    );
    let out = problems(&store, &fake, now()).unwrap();
    assert_eq!(ids(&out), ["review-job-gone", "review-job-overdue"]);
    let gone = find(&out, "review-job-gone");
    assert_eq!(
        gone.what,
        "2 review jobs marked running whose process is gone: T-002 (pid 222), T-003 (no pid)"
    );
    assert!(
        gone.fix
            .starts_with("should have been finished by the review queue")
    );
    let overdue = find(&out, "review-job-overdue");
    assert_eq!(
        overdue.what,
        "1 review job running longer than RUN_DEADLINE_SEC (7200 s): T-004 (2 h 1 min)"
    );
    assert!(
        overdue
            .fix
            .starts_with("should have been ended by the review runner")
    );
    let mut calls = fake.calls();
    calls.sort();
    assert_eq!(
        calls,
        [
            "ps -o lstart= -p 111",
            "ps -o lstart= -p 222",
            "ps -o lstart= -p 444"
        ]
    );
}

#[test]
fn worktrees_left_on_disk_for_done_or_archived_cards() {
    let (dir, _p, store) = new_db();
    let wt = |name: &str| {
        let p = dir.path().join(name);
        std::fs::create_dir(&p).unwrap();
        p
    };
    // never cleaned up, card done
    card(&store, "T-001", "done", 60, false);
    worker(&store, "T-001", "done", Some(&wt("kb-t-001")), None);
    // cleanup failed, card archived while blocked
    card(&store, "T-002", "blocked", 60, true);
    worker(
        &store,
        "T-002",
        "blocked",
        Some(&wt("kb-t-002")),
        Some("failed"),
    );
    // closed on purpose (PR not merged): kept, not a problem
    card(&store, "T-003", "done", 60, false);
    worker(
        &store,
        "T-003",
        "done",
        Some(&wt("kb-t-003")),
        Some("closed"),
    );
    // already gone from disk
    card(&store, "T-004", "done", 60, false);
    worker(
        &store,
        "T-004",
        "done",
        Some(&dir.path().join("nope")),
        None,
    );
    // blocked, not archived: cleanup keeps the files, not a problem
    card(&store, "T-005", "blocked", 60, false);
    worker(&store, "T-005", "blocked", Some(&wt("kb-t-005")), None);
    // an older row with the same worktree: reported once, from the newest row
    let six = wt("kb-t-006");
    card(&store, "T-006", "done", 60, false);
    worker(&store, "T-006", "cancelled", Some(&six), Some("closed"));
    worker(&store, "T-006", "done", Some(&six), None);
    let out = problems(&store, &FakeCmd::new(), now()).unwrap();
    assert_eq!(ids(&out), ["stale-worktree"]);
    let p = &out[0];
    assert_eq!(
        p.what,
        "3 worktrees still on disk for done or archived cards: \
         T-001 kb-t-001 (done, cleanup never ran), T-002 kb-t-002 (archived blocked, cleanup \
         failed), T-006 kb-t-006 (done, cleanup never ran)"
    );
    assert!(
        p.fix
            .starts_with("should have been removed by worktree cleanup")
    );
}

#[test]
fn in_progress_cards_without_a_worker_or_recent_activity() {
    let (_d, _p, store) = new_db();
    let day = 24 * 3600;
    // idle for two days, worker released by the sync
    card(&store, "T-001", "in_progress", 2 * day, false);
    worker(&store, "T-001", "done", None, None);
    // idle, never had a worker
    card(&store, "T-002", "in_progress", 3 * day, false);
    // idle but its worker still runs: the gone-worker check owns it
    card(&store, "T-003", "in_progress", 2 * day, false);
    worker(&store, "T-003", "running", None, None);
    // old move but a recent comment
    card(&store, "T-004", "in_progress", 2 * day, false);
    // old move but a recent agent status
    card(&store, "T-005", "in_progress", 2 * day, false);
    // archived
    card(&store, "T-006", "in_progress", 2 * day, true);
    // moved recently
    card(&store, "T-007", "in_progress", 60, false);
    exec(
        &store,
        &format!(
            "INSERT INTO task_history (task_id, ts, actor, action, comment) VALUES \
               ('T-001', '{old}', 'user', 'comment', 'x'), \
               ('T-004', '{new}', 'user', 'comment', 'x'); \
             INSERT INTO task_agent_status (task_id, state, source, updated_at) VALUES \
               ('T-005', 'working', 'hook', '{new}');",
            old = ago(2 * day - 60),
            new = ago(3600)
        ),
    );
    let out = problems(&store, &FakeCmd::new(), now()).unwrap();
    assert_eq!(ids(&out), ["idle-in-progress"]);
    let p = &out[0];
    assert_eq!(
        p.what,
        "2 cards in in_progress with no running worker and no activity for 24 h: \
         T-001 (worker released done, idle 47 h), T-002 (never had a worker, idle 72 h)"
    );
    assert!(
        p.fix
            .starts_with("should have been caught by the sync's re-open")
    );
}

#[test]
fn long_lists_are_cut() {
    let (_d, _p, store) = new_db();
    for n in 1..=12 {
        let id = format!("T-{n:03}");
        card(&store, &id, "done", 60, false);
        worker(&store, &id, "running", None, None);
    }
    let out = problems(&store, &FakeCmd::new(), now()).unwrap();
    assert!(
        out[0].what.ends_with("T-010 (done) and 2 more"),
        "{}",
        out[0].what
    );
}

/// Every table doctor reads, as text, to prove it changed nothing.
fn dump(store: &Store) -> Vec<String> {
    store
        .read(|c| {
            let mut out = Vec::new();
            for t in [
                "tasks",
                "task_history",
                "workers",
                "command_jobs",
                "command_runs",
                "task_agent_status",
                "meta",
            ] {
                let mut st = c.prepare(&format!("SELECT * FROM {t} ORDER BY rowid"))?;
                let n = st.column_count();
                let rows = st.query_map([], |r| {
                    let cells: Vec<String> = (0..n)
                        .map(|i| format!("{:?}", r.get_ref(i).unwrap()))
                        .collect();
                    Ok(format!("{t}: {}", cells.join("|")))
                })?;
                for row in rows {
                    out.push(row?);
                }
            }
            Ok(out)
        })
        .unwrap()
}

#[test]
fn doctor_lists_them_and_writes_nothing() {
    let (dir, path, store) = new_db();
    card(&store, "T-001", "done", 60, false);
    worker(&store, "T-001", "running", None, None);
    card(&store, "T-002", "testing", 60, false);
    exec(
        &store,
        &format!(
            "INSERT INTO command_jobs (rule_key, task_id, state, rule_name, ctx, pid, \
             proc_start, queued_at, started_at) VALUES ('builtin:review', 'T-002', 'running', \
             'review', '{{}}', 222, 'then', '{t}', '{t}');",
            t = ago(60)
        ),
    );
    let wt = dir.path().join("kb-t-003");
    std::fs::create_dir(&wt).unwrap();
    card(&store, "T-003", "done", 60, false);
    worker(&store, "T-003", "done", Some(&wt), None);
    card(&store, "T-004", "in_progress", 3 * 24 * 3600, false);
    let before = dump(&store);
    let fake = FakeCmd::new();
    fake.on("ps", CmdOutput::fail(1, ""));
    let r = doctor_with(&path, None, &fake, now()).unwrap();
    assert_eq!(
        ids(&r.problems),
        [
            "worker-slot-held",
            "review-job-gone",
            "stale-worktree",
            "idle-in-progress"
        ]
    );
    assert_eq!(dump(&store), before);
    // only ps was run, nothing that changes state
    assert!(fake.calls().iter().all(|c| c.starts_with("ps -o lstart=")));
}
