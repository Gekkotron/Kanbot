//! Cards a worker blocked on a transient error come back (docs/BEHAVIOR.md, A.1.8).

use chrono::{TimeDelta, Utc};

use super::*;
use crate::autopilot::caps::Caps;
use crate::autopilot::sync::{checkpoint, run_sync};
use crate::autopilot::sync_fixture::*;
use crate::domain::question::MESSAGE_PREFIX;
use crate::domain::retry::try_comment;
use crate::domain::stopped::block_resume_prompt;
use crate::ext::cmd::CmdOutput;
use crate::store::task_ops;

const ERR: &str = "API Error: Connection error.";

fn blocked_as(s: &Setup, actor: &str, from: &str, comment: &str) {
    let worker = format!("claude:{}", s.card);
    s.f.ctx
        .store
        .write(|tx| {
            task_ops::move_to(tx, &s.card, from, &worker, None, None, None)?;
            task_ops::move_to(tx, &s.card, "blocked", actor, Some(comment), None, None)
        })
        .unwrap();
}

fn block(s: &Setup, comment: &str) {
    blocked_as(s, &format!("claude:{}", s.card), "in_progress", comment);
}

fn sweep(s: &Setup, minutes: i64) -> Vec<String> {
    sweep_in(s, minutes, &Caps::default(), false)
}

/// A sweep under `caps` (no project override, no high-priority project), held or not.
fn sweep_in(s: &Setup, minutes: i64, caps: &Caps, held: bool) -> Vec<String> {
    let room = Room {
        caps,
        high: &[],
        projects: &[],
        held,
    };
    recover_worker_blocks(&s.f.ctx, Utc::now() + TimeDelta::minutes(minutes), &room)
}

fn row(s: &Setup) -> Option<recovery::Episode> {
    s.f.ctx
        .store
        .read(|c| recovery::get(c, &s.card, PATH_WORKER_BLOCK))
        .unwrap()
}

fn texts(s: &Setup) -> Vec<String> {
    s.f.comments(&s.card).into_iter().map(|c| c.1).collect()
}

fn count(s: &Setup, prefix: &str) -> usize {
    texts(s).iter().filter(|t| t.starts_with(prefix)).count()
}

fn sends(s: &Setup) -> Vec<String> {
    s.f.fake
        .calls()
        .into_iter()
        .filter(|c| c.contains("agent send"))
        .collect()
}

fn idle(s: &Setup) {
    agent_rules(s, "idle", &format!("Blocked: {ERR}"));
    s.f.fake.on("/fake/bin/se agent send", CmdOutput::ok("{}"));
    s.f.fake.missing("gh");
}

#[test]
fn a_worker_network_block_returns_and_is_resumed() {
    let s = setup();
    idle(&s);
    block(&s, &format!("Blocked: {ERR}"));
    run_sync(&s.f.ctx); // the worker is released as blocked
    assert!(sweep(&s, 0).is_empty());
    assert_eq!(count(&s, "↻ waiting"), 1);
    assert!(sweep(&s, 1).is_empty(), "not due yet");
    assert_eq!(s.f.status(&s.card), "blocked");

    assert_eq!(sweep(&s, 6), vec![s.card.clone()]);
    assert_eq!(s.f.status(&s.card), "in_progress");
    assert!(texts(&s).contains(&try_comment(1, ERR)), "{:?}", texts(&s));
    assert_eq!(count(&s, "worktree"), 0, "its worktree was not cleaned up");
    let r = row(&s).unwrap();
    assert_eq!((r.tries, r.pending, r.next_at), (1, true, None));

    run_sync(&s.f.ctx);
    let sent = sends(&s);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(
        sent[0].contains(&block_resume_prompt("In progress", ERR)),
        "{}",
        sent[0]
    );
    assert!(!row(&s).unwrap().pending);
    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 1, "resumed once");
}

#[test]
fn a_second_block_within_two_hours_continues_the_backoff() {
    let s = setup();
    block(&s, &format!("Blocked: {ERR}"));
    sweep(&s, 0);
    assert_eq!(sweep(&s, 6), vec![s.card.clone()]);
    block(&s, &format!("Blocked: {ERR}"));
    sweep(&s, 6);
    let r = row(&s).unwrap();
    assert_eq!(r.tries, 1, "tries are kept");
    assert_eq!(count(&s, "↻ waiting"), 1, "no second waiting comment");
    assert!(sweep(&s, 9).is_empty(), "the second wait is 10 min");
    assert_eq!(sweep(&s, 17), vec![s.card.clone()]);
    assert_eq!(row(&s).unwrap().tries, 2);
    assert!(texts(&s).contains(&try_comment(2, ERR)));
}

#[test]
fn a_block_after_the_gap_starts_a_new_episode() {
    let s = setup();
    block(&s, &format!("Blocked: {ERR}"));
    sweep(&s, 0);
    sweep(&s, 6);
    s.f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE task_history SET ts='2026-12-01T00:00:00+00:00' \
                 WHERE task_id=?1 AND comment LIKE '↻ trying again%'",
                [&s.card],
            )?;
            tx.execute(
                "UPDATE recovery SET started_at='2026-12-01T00:00:00+00:00'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    block(&s, &format!("Blocked: {ERR}"));
    sweep(&s, 0);
    assert_eq!(row(&s).unwrap().tries, 0);
    assert_eq!(count(&s, "↻ waiting"), 2);
}

#[test]
fn a_prose_block_is_never_touched() {
    let s = setup();
    block(&s, "Blocked: tests failed after a timeout");
    assert!(sweep(&s, 0).is_empty());
    assert!(sweep(&s, 600).is_empty());
    assert_eq!(s.f.status(&s.card), "blocked");
    assert!(row(&s).is_none());
    assert_eq!(count(&s, "↻"), 0);
}

#[test]
fn a_block_from_testing_is_left_alone() {
    let s = setup();
    blocked_as(
        &s,
        &format!("claude:{}", s.card),
        "testing",
        &format!("Blocked: {ERR}"),
    );
    assert!(sweep(&s, 600).is_empty());
    assert!(row(&s).is_none());
    assert_eq!(s.f.status(&s.card), "blocked");
}

#[test]
fn a_card_a_person_blocked_is_never_touched() {
    let s = setup();
    blocked_as(&s, "user", "in_progress", ERR);
    assert!(sweep(&s, 600).is_empty());
    assert!(row(&s).is_none());
    assert_eq!(s.f.status(&s.card), "blocked");
}

#[test]
fn a_person_moved_card_is_left_alone() {
    let s = setup();
    block(&s, &format!("Blocked: {ERR}"));
    sweep(&s, 0);
    assert!(row(&s).is_some());
    // The history clock has a one second resolution: the person acts after the block.
    s.f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE recovery SET started_at='2026-12-01T00:00:00+00:00'",
                [],
            )?;
            task_ops::move_to(tx, &s.card, "analyst", "user", None, None, None)?;
            task_ops::move_to(tx, &s.card, "blocked", "user", Some(ERR), None, None)
        })
        .unwrap();
    assert!(sweep(&s, 600).is_empty());
    assert!(row(&s).is_none(), "the person's move ended the wait");
    assert_eq!(s.f.status(&s.card), "blocked");
}

#[test]
fn a_card_in_another_column_ends_the_wait() {
    let s = setup();
    block(&s, &format!("Blocked: {ERR}"));
    sweep(&s, 0);
    s.f.ctx
        .store
        .write(|tx| task_ops::move_to(tx, &s.card, "testing", "claude:x", None, None, None))
        .unwrap();
    sweep(&s, 1);
    assert!(row(&s).is_none());
}

#[test]
fn a_permanent_block_ends_the_wait() {
    let s = setup();
    block(&s, &format!("Blocked: {ERR}"));
    sweep(&s, 0);
    block(&s, "Blocked: cannot continue, the spec is unclear");
    assert!(sweep(&s, 600).is_empty());
    assert!(row(&s).is_none());
    assert_eq!(s.f.status(&s.card), "blocked");
}

#[test]
fn nothing_moves_while_automation_is_paused() {
    let s = setup();
    block(&s, "Blocked: usage limit reached");
    sweep(&s, 0);
    assert_eq!(row(&s).unwrap().class, "usage_limit");
    s.f.settings(&[("automation_paused", 1)]);
    assert!(sweep(&s, 100_000).is_empty());
    assert_eq!(s.f.status(&s.card), "blocked");
}

#[test]
fn a_person_comment_does_not_end_the_wait() {
    let s = setup();
    idle(&s);
    block(&s, &format!("Blocked: {ERR}"));
    run_sync(&s.f.ctx);
    checkpoint(&s.f.ctx, &s.card, |m| {
        m.q_at = Some("2026-12-01T00:00:00+00:00".into())
    })
    .unwrap();
    sweep(&s, 0);
    s.f.ctx
        .store
        .write(|tx| task_ops::comment(tx, &s.card, "check the proxy", "user"))
        .unwrap();
    assert!(sweep(&s, 1).is_empty());
    assert!(row(&s).is_some(), "the comment kept the row");
    assert_eq!(sweep(&s, 6), vec![s.card.clone()]);
    run_sync(&s.f.ctx);
    let sent = sends(&s);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let want = format!(
        "{}\n\n{MESSAGE_PREFIX}check the proxy",
        block_resume_prompt("In progress", ERR)
    );
    assert!(sent[0].contains(&want), "{}", sent[0]);
    assert!(!row(&s).unwrap().pending);
}

fn assert_left_alone(s: &Setup) {
    for minutes in [0, 600] {
        assert!(sweep(s, minutes).is_empty());
    }
    assert!(row(s).is_none());
    assert_eq!(count(s, "↻"), 0);
    assert_eq!(s.f.status(&s.card), "blocked");
}

fn sql(s: &Setup, stmt: &str) {
    s.f.ctx
        .store
        .write(|tx| tx.execute(stmt, []).map(|_| ()).map_err(Into::into))
        .unwrap();
}

#[test]
fn an_old_block_whose_worktree_was_cleaned_up_is_not_moved() {
    let s = setup();
    block(&s, &format!("Blocked: {ERR}"));
    sql(
        &s,
        "UPDATE workers SET state='blocked', released_by='kanban-sync', worktree_cleanup='closed'",
    );
    assert_left_alone(&s);
}

#[test]
fn a_block_by_another_cards_worker_is_left_alone() {
    let s = setup();
    blocked_as(&s, "claude:T-2", "in_progress", &format!("Blocked: {ERR}"));
    assert_left_alone(&s);
}

#[test]
fn a_block_with_no_worker_row_is_left_alone() {
    let s = setup();
    block(&s, &format!("Blocked: {ERR}"));
    sql(&s, "DELETE FROM workers");
    assert_left_alone(&s);
}

#[test]
fn a_worker_released_by_someone_else_is_left_alone() {
    let s = setup();
    block(&s, &format!("Blocked: {ERR}"));
    sql(
        &s,
        "UPDATE workers SET state='done', released_by='autopilot'",
    );
    assert_left_alone(&s);
}

#[test]
fn a_due_worker_block_waits_for_a_free_slot() {
    let s = setup();
    block(&s, &format!("Blocked: {ERR}"));
    sweep(&s, 0);
    let before = row(&s).unwrap();
    // Another card's worker fills the project's only slot.
    let other = s.f.card_in("demo", "other", "in_progress", "normal");
    s.f.worker(&other, "demo", WorkerState::Running, Some("/work/wt-2"));
    let full = Caps {
        total: 4,
        per_project: 1,
    };
    assert!(sweep_in(&s, 6, &full, false).is_empty());
    assert_eq!(s.f.status(&s.card), "blocked");
    assert_eq!(row(&s).unwrap(), before, "no try counted, next_at kept");
    assert_eq!(count(&s, "↻ trying again"), 0);
    // The board cap and a hold stop it too.
    let board = Caps {
        total: 1,
        per_project: 4,
    };
    assert!(sweep_in(&s, 6, &board, false).is_empty());
    assert!(sweep_in(&s, 6, &Caps::default(), true).is_empty());
    assert_eq!(s.f.status(&s.card), "blocked");
    // A slot frees up: the next pass moves it.
    s.f.ctx
        .store
        .write(|tx| {
            tx.execute("UPDATE workers SET state='done' WHERE task_id=?1", [&other])?;
            Ok(())
        })
        .unwrap();
    assert_eq!(sweep_in(&s, 7, &full, false), vec![s.card.clone()]);
    assert_eq!(s.f.status(&s.card), "in_progress");
}

#[test]
fn a_start_try_does_not_continue_a_worker_block_episode() {
    let s = setup();
    block(&s, &format!("Blocked: {ERR}"));
    sweep(&s, 0);
    sweep(&s, 6);
    assert_eq!(row(&s).unwrap().tries, 1);
    // That episode is old; a start block of the same card was tried again just now (the same
    // comment, but a move to Approved).
    s.f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE task_history SET ts='2026-12-01T00:00:00+00:00' \
                 WHERE task_id=?1 AND comment LIKE '↻ trying again%'",
                [&s.card],
            )?;
            tx.execute(
                "UPDATE recovery SET started_at='2026-12-01T00:00:00+00:00'",
                [],
            )?;
            let me = crate::domain::actor::AUTOPILOT_ACTOR;
            task_ops::move_to(tx, &s.card, "blocked", me, Some("autopilot: start"), None, None)?;
            task_ops::move_to(tx, &s.card, "approved", me, Some(&try_comment(1, ERR)), None, None)
        })
        .unwrap();
    s.f.ctx
        .store
        .write(|tx| {
            let w = format!("claude:{}", s.card);
            task_ops::move_to(tx, &s.card, "analyst", &w, None, None, None)?;
            task_ops::move_to(tx, &s.card, "blocked", &w, Some("Blocked: API Error: Connection error."), None, None)
        })
        .unwrap();
    sweep(&s, 0);
    assert_eq!(row(&s).unwrap().tries, 0, "a new episode");
    assert_eq!(count(&s, "↻ waiting"), 2);
}
