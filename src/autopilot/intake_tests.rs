use super::*;
use crate::autopilot::testutil::Fixture;
use crate::store::task_ops;

pub(crate) fn say(f: &Fixture, card: &str, actor: &str, text: &str) {
    f.ctx
        .store
        .write(|tx| task_ops::comment(tx, card, text, actor))
        .unwrap();
}

pub(crate) fn waiting(f: &Fixture, card: &str) -> Vec<i64> {
    f.ctx
        .store
        .read(|c| worker_sync::get(c, card))
        .unwrap()
        .map(|m| m.waiting)
        .unwrap_or_default()
}

/// A board whose intake has already set its cursor.
fn board() -> Fixture {
    let f = Fixture::new();
    run_intake(&f.ctx, Autopilot::On).unwrap();
    f
}

#[test]
fn the_first_run_starts_at_the_newest_row() {
    let f = Fixture::new();
    let card = f.card("old", "testing");
    say(&f, &card, "user", "said before the intake existed");
    assert_eq!(
        run_intake(&f.ctx, Autopilot::On).unwrap(),
        Intake::default()
    );
    assert!(waiting(&f, &card).is_empty());
    assert_eq!(
        run_intake(&f.ctx, Autopilot::On).unwrap(),
        Intake::default()
    );
}

#[test]
fn human_comments_on_open_cards_are_queued_once() {
    let f = board();
    let card = f.card("c", "testing");
    f.worker(&card, "default", WorkerState::Done, Some("/wt/c"));
    say(&f, &card, "user", "first");
    say(&f, &card, "claude:T-001", "an agent never wakes anything");
    say(&f, &card, "user", "second");
    let out = run_intake(&f.ctx, Autopilot::On).unwrap();
    assert_eq!(out.queued, std::slice::from_ref(&card));
    assert_eq!(waiting(&f, &card).len(), 2);
    assert_eq!(
        run_intake(&f.ctx, Autopilot::On).unwrap(),
        Intake::default(),
        "the cursor moved past them"
    );
    assert_eq!(waiting(&f, &card).len(), 2);
}

#[test]
fn backlog_done_and_archived_cards_get_a_note_and_no_queue() {
    let f = board();
    let backlog = f.card("b", "backlog");
    let done = f.card("d", "done");
    let archived = f.card("a", "testing");
    f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE tasks SET archived_at='2026-12-01T00:00:00+00:00' WHERE id=?1",
                [&archived],
            )?;
            Ok(())
        })
        .unwrap();
    for c in [&backlog, &done, &archived] {
        say(&f, c, "user", "note");
        say(&f, c, "user", "another");
    }
    let out = run_intake(&f.ctx, Autopilot::On).unwrap();
    assert_eq!(out.noted, [backlog.clone(), done.clone(), archived.clone()]);
    for (c, why) in [
        (&backlog, "the card is in Backlog"),
        (&done, "the card is in Done"),
        (&archived, "the card is archived"),
    ] {
        assert!(waiting(&f, c).is_empty());
        let notes: Vec<_> = f
            .comments(c)
            .into_iter()
            .filter(|(a, _)| a == SYNC_ACTOR)
            .collect();
        assert_eq!(
            notes,
            [(
                SYNC_ACTOR.to_string(),
                format!("💬 noted, no worker woken: {why}")
            )],
            "one note for the batch"
        );
    }
}

#[test]
fn approved_cards_leave_it_to_the_brief() {
    let f = board();
    let card = f.card("c", "approved");
    say(&f, &card, "user", "hint for the worker");
    assert_eq!(
        run_intake(&f.ctx, Autopilot::On).unwrap(),
        Intake::default()
    );
    assert!(waiting(&f, &card).is_empty());
}

#[test]
fn while_off_only_a_running_worker_keeps_the_comment() {
    let f = board();
    let idle = f.card("idle", "testing");
    let busy = f.card("busy", "in_progress");
    f.worker(&idle, "default", WorkerState::Done, Some("/wt/idle"));
    f.worker(&busy, "default", WorkerState::Running, Some("/wt/busy"));
    say(&f, &idle, "user", "a");
    say(&f, &busy, "user", "b");
    run_while_off(&f.ctx, false);
    assert!(waiting(&f, &idle).is_empty());
    assert_eq!(waiting(&f, &busy).len(), 1);
    assert_eq!(
        f.comments(&idle).last().unwrap().1,
        "💬 noted, no worker woken: the autopilot is off"
    );
    say(&f, &idle, "user", "c");
    run_while_off(&f.ctx, true);
    assert_eq!(
        f.comments(&idle).last().unwrap().1,
        "💬 noted, no worker woken: automation is paused"
    );
}

#[test]
fn a_card_assigned_to_a_person_gets_a_note() {
    let f = board();
    let card = f.card("c", "in_progress");
    f.ctx
        .store
        .write(|tx| task_ops::assign(tx, &card, Some("user"), "user"))
        .unwrap();
    say(&f, &card, "user", "I am on it myself");
    let out = run_intake(&f.ctx, Autopilot::On).unwrap();
    assert_eq!(out.noted, std::slice::from_ref(&card));
    assert!(waiting(&f, &card).is_empty());
    assert_eq!(
        f.comments(&card).last().unwrap().1,
        "💬 noted, no worker woken: the card is assigned to a person"
    );
}

#[test]
fn a_card_the_autopilot_never_worked_on_gets_a_note() {
    // an interactive session works it: a comment is guidance for that session
    let f = board();
    let card = f.card("c", "testing");
    say(&f, &card, "user", "LGTM");
    let out = run_intake(&f.ctx, Autopilot::On).unwrap();
    assert_eq!(out.noted, std::slice::from_ref(&card));
    assert!(waiting(&f, &card).is_empty());
    assert_eq!(
        f.comments(&card).last().unwrap().1,
        "💬 noted, no worker woken: the autopilot has not worked on the card"
    );
}
