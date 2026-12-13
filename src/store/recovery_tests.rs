use chrono::{DateTime, TimeDelta, Utc};

use super::*;
use crate::domain::actor::SYNC_ACTOR;
use crate::domain::retry::next_try_at;
use crate::domain::time::{format_iso, parse_iso};
use crate::domain::transient::{Class, Failure};
use crate::store::history;
use crate::store::testutil::{add_task, temp_store};

const T: &str = "T-001";

fn t0() -> DateTime<Utc> {
    parse_iso("2026-12-11T10:00:00+00:00").unwrap()
}

fn net() -> Failure {
    Failure {
        class: Class::Network,
        kind: "timeout",
    }
}

fn fail(tx: &Connection, episode: &str, cont: bool, now: DateTime<Utc>) -> Result<Episode> {
    failed(
        tx,
        T,
        PATH_START,
        episode,
        cont,
        net(),
        "boom",
        now,
        None,
        "autopilot",
    )
}

fn comments(c: &Connection) -> Vec<String> {
    history::for_task(c, T, None)
        .unwrap()
        .into_iter()
        .filter(|h| h.action == "comment")
        .filter_map(|h| h.comment)
        .collect()
}

fn setup() -> (tempfile::TempDir, crate::store::Store) {
    let (d, s) = temp_store();
    add_task(&s, T);
    (d, s)
}

#[test]
fn failed_starts_an_episode_with_one_waiting_comment() {
    let (_d, s) = setup();
    let e = s.write(|tx| fail(tx, "e1", false, t0())).unwrap();
    let next = next_try_at(Class::Network, 1, t0(), None);
    assert_eq!(e.tries, 0);
    assert_eq!(e.class, "network");
    assert_eq!(e.error, "boom");
    assert_eq!(e.started_at, format_iso(t0()));
    assert_eq!(e.noted_at, format_iso(t0()));
    assert_eq!(e.next_at, Some(format_iso(next)));
    assert!(!e.pending);
    let got = s.read(|c| get(c, T, PATH_START)).unwrap();
    assert_eq!(got, Some(e));
    let cs = s.read(|c| Ok(comments(c))).unwrap();
    assert_eq!(cs.len(), 1);
    assert!(cs[0].starts_with("↻ waiting"));
}

#[test]
fn a_second_failure_moves_next_at_without_a_comment() {
    let (_d, s) = setup();
    s.write(|tx| fail(tx, "e1", false, t0())).unwrap();
    s.write(|tx| tried(tx, T, PATH_START, false)).unwrap();
    let now = t0() + TimeDelta::minutes(10);
    let e = s.write(|tx| fail(tx, "e1", false, now)).unwrap();
    assert_eq!(e.tries, 1);
    assert_eq!(
        e.next_at,
        Some(format_iso(next_try_at(Class::Network, 2, now, None)))
    );
    assert_eq!(e.started_at, format_iso(t0()));
    assert_eq!(s.read(|c| Ok(comments(c))).unwrap().len(), 1);
}

#[test]
fn a_failure_six_hours_on_posts_still_failing() {
    let (_d, s) = setup();
    s.write(|tx| fail(tx, "e1", false, t0())).unwrap();
    s.write(|tx| tried(tx, T, PATH_START, false)).unwrap();
    let now = t0() + TimeDelta::hours(6);
    let e = s.write(|tx| fail(tx, "e1", false, now)).unwrap();
    assert_eq!(e.noted_at, format_iso(now));
    let cs = s.read(|c| Ok(comments(c))).unwrap();
    assert_eq!(cs.len(), 2);
    assert!(cs[1].starts_with("↻ still failing"));
}

#[test]
fn another_episode_starts_over() {
    let (_d, s) = setup();
    s.write(|tx| fail(tx, "e1", false, t0())).unwrap();
    s.write(|tx| tried(tx, T, PATH_START, false)).unwrap();
    let now = t0() + TimeDelta::hours(1);
    let e = s.write(|tx| fail(tx, "e2", false, now)).unwrap();
    assert_eq!((e.tries, e.episode.as_str()), (0, "e2"));
    assert_eq!(e.started_at, format_iso(now));
    assert_eq!(e.noted_at, format_iso(now));
    let cs = s.read(|c| Ok(comments(c))).unwrap();
    assert_eq!(cs.len(), 2);
    assert!(cs[1].starts_with("↻ waiting"));
}

#[test]
fn a_continued_episode_keeps_its_tries() {
    let (_d, s) = setup();
    s.write(|tx| fail(tx, "e1", false, t0())).unwrap();
    s.write(|tx| tried(tx, T, PATH_START, false)).unwrap();
    s.write(|tx| tried(tx, T, PATH_START, false)).unwrap();
    let now = t0() + TimeDelta::hours(1);
    let e = s.write(|tx| fail(tx, "e2", true, now)).unwrap();
    assert_eq!((e.tries, e.episode.as_str()), (2, "e2"));
    assert_eq!(e.started_at, format_iso(t0()));
    assert_eq!(
        e.next_at,
        Some(format_iso(next_try_at(Class::Network, 3, now, None)))
    );
    assert_eq!(s.read(|c| Ok(comments(c))).unwrap().len(), 1);
}

#[test]
fn tried_counts_and_clears_next_at() {
    let (_d, s) = setup();
    s.write(|tx| fail(tx, "e1", false, t0())).unwrap();
    s.write(|tx| tried(tx, T, PATH_START, true)).unwrap();
    let e = s.read(|c| get(c, T, PATH_START)).unwrap().unwrap();
    assert_eq!((e.tries, e.next_at, e.pending), (1, None, true));
    assert_eq!(s.read(|c| list(c, PATH_START)).unwrap().len(), 1);
    assert!(s.read(|c| list(c, PATH_WORKER_STOP)).unwrap().is_empty());
}

#[test]
fn end_deletes() {
    let (_d, s) = setup();
    s.write(|tx| fail(tx, "e1", false, t0())).unwrap();
    assert!(s.write(|tx| end(tx, T, PATH_START)).unwrap());
    assert!(!s.write(|tx| end(tx, T, PATH_START)).unwrap());
    assert_eq!(s.read(|c| get(c, T, PATH_START)).unwrap(), None);
}

#[test]
fn rows_survive_a_reopen() {
    let (dir, s) = setup();
    let e = s.write(|tx| fail(tx, "e1", false, t0())).unwrap();
    drop(s);
    let s2 = crate::store::Store::open_with(
        &dir.path().join("tasks.db"),
        crate::store::OpenMode::Existing,
        &crate::store::DefaultProject::default(),
    )
    .unwrap();
    assert_eq!(s2.read(|c| get(c, T, PATH_START)).unwrap(), Some(e));
}

#[test]
fn person_moved_since_ignores_machines() {
    let (_d, s) = setup();
    let ins = |actor: &str, ts: &str| {
        s.write(|tx| {
            history::insert(
                tx,
                T,
                ts,
                actor,
                "move",
                (Some("todo"), Some("blocked")),
                None,
            )
        })
        .unwrap()
    };
    let since = "2026-12-11T10:00:00+00:00";
    ins("autopilot", "2026-12-11T10:05:00+00:00");
    ins("claude:T-1", "2026-12-11T10:06:00+00:00");
    ins("user", "2026-12-11T09:00:00+00:00");
    assert!(!s.read(|c| person_moved_since(c, T, since)).unwrap());
    ins("user", "2026-12-11T10:07:00+00:00");
    assert!(s.read(|c| person_moved_since(c, T, since)).unwrap());
}

#[test]
fn clear_pending_resets_only_the_flag() {
    let (_d, s) = setup();
    s.write(|tx| {
        fail(tx, "e1", false, t0())?;
        tried(tx, T, PATH_START, true)
    })
    .unwrap();
    let before = s.read(|c| get(c, T, PATH_START)).unwrap().unwrap();
    assert!(before.pending);
    s.write(|tx| clear_pending(tx, T, PATH_START)).unwrap();
    let after = s.read(|c| get(c, T, PATH_START)).unwrap().unwrap();
    assert_eq!(
        after,
        Episode {
            pending: false,
            ..before
        }
    );
    // no row, no error
    s.write(|tx| clear_pending(tx, T, PATH_WORKER_BLOCK))
        .unwrap();
}

#[test]
fn last_resume_is_the_newest_resumed_comment_of_the_sync_since_the_start() {
    let (_d, s) = setup();
    let ins = |actor: &str, ts: &str, text: &str| {
        s.write(|tx| history::insert(tx, T, ts, actor, "comment", (None, None), Some(text)))
            .unwrap()
    };
    let since = "2026-12-11T10:00:00+00:00";
    assert_eq!(s.read(|c| last_resume(c, T, since)).unwrap(), None);
    let resumed = "↻ resumed after: API Error: Connection error.";
    ins(SYNC_ACTOR, "2026-12-11T09:00:00+00:00", resumed);
    ins("user", "2026-12-11T10:30:00+00:00", resumed);
    ins(
        SYNC_ACTOR,
        "2026-12-11T10:40:00+00:00",
        "↪ sent to the worker",
    );
    assert_eq!(s.read(|c| last_resume(c, T, since)).unwrap(), None);
    ins(SYNC_ACTOR, "2026-12-11T10:10:00+00:00", resumed);
    ins(SYNC_ACTOR, "2026-12-11T10:20:00+00:00", resumed);
    assert_eq!(
        s.read(|c| last_resume(c, T, since)).unwrap().as_deref(),
        Some("2026-12-11T10:20:00+00:00")
    );
}
