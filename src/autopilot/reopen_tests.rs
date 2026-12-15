use super::*;
use crate::autopilot::sync::{checkpoint, run_sync};
use crate::autopilot::sync_fixture::*;
use crate::ext::cmd::CmdOutput;
use crate::store::{task_ops, worker_ops};

const ENDED: &str = "2026-12-01T10:00:00+00:00";

/// A named change to a released row.
type Case = (&'static str, fn(&mut Worker));

fn released(state: WorkerState) -> Worker {
    Worker {
        id: 1,
        task_id: "T-1".into(),
        project_id: "p".into(),
        label: "T-1 x".into(),
        worktree: Some("/wt/kb-t-1".into()),
        branch: Some("feat/x".into()),
        target: Some("t:1".into()),
        pr: None,
        state,
        started: "2026-12-01T09:00:00+00:00".into(),
        ended: Some(ENDED.into()),
        released_by: Some(SYNC_RELEASER.into()),
        worktree_cleanup: None,
        cleanup_checked: None,
        gone_since: None,
        model: None,
        provider: None,
    }
}

#[test]
fn a_worker_released_by_the_sync_comes_back_with_its_card() {
    for state in [WorkerState::Done, WorkerState::Blocked] {
        let w = released(state);
        for status in ["analyst", "in_progress"] {
            assert!(
                should_reopen(&w, status, "2026-12-01T11:00:00+00:00"),
                "{status}"
            );
        }
        assert!(
            should_reopen(&w, "in_progress", ENDED),
            "moved in the same second"
        );
    }
}

#[test]
fn other_workers_and_cards_stay_released() {
    let later = "2026-12-01T11:00:00+00:00";
    for status in [
        "testing",
        "uat",
        "done",
        "blocked",
        "cancelled",
        "approved",
        "backlog",
    ] {
        assert!(
            !should_reopen(&released(WorkerState::Done), status, later),
            "{status}"
        );
    }
    let w = released(WorkerState::Done);
    assert!(
        !should_reopen(&w, "in_progress", "2026-12-01T09:59:59+00:00"),
        "moved before"
    );
    let cases: [Case; 5] = [
        ("cancelled", |w| w.state = WorkerState::Cancelled),
        ("running", |w| w.state = WorkerState::Running),
        ("released by the autopilot", |w| {
            w.released_by = Some("autopilot".into())
        }),
        ("worktree cleaned up", |w| {
            w.worktree_cleanup = Some("closed".into())
        }),
        ("no worktree", |w| w.worktree = None),
    ];
    for (why, change) in cases {
        let mut w = released(WorkerState::Done);
        change(&mut w);
        assert!(!should_reopen(&w, "in_progress", later), "{why}");
    }
}

/// The T-385 case: the card went to Testing with a PR, so its worker was released; a person
/// moves it back to In progress and comments. The next pass re-opens the worker and relays
/// the comment.
#[test]
fn a_card_moved_back_gets_its_worker_and_the_persons_comment() {
    let s = setup();
    agent_rules(&s, "idle", "PR #7 is open, all checks green.");
    s.f.fake.on("/fake/bin/se agent send", CmdOutput::ok("{}"));
    s.f.fake.missing("gh");
    s.f.ctx
        .store
        .write(|tx| {
            task_ops::add_link(tx, &s.card, "pr", PR)?;
            task_ops::move_to(tx, &s.card, "testing", "claude:T-1", None, None, None)
        })
        .unwrap();
    run_sync(&s.f.ctx);
    assert_eq!(s.f.worker_row(s.worker).state, WorkerState::Done);
    checkpoint(&s.f.ctx, &s.card, |m| {
        m.q_at = Some("2026-12-01T00:00:00+00:00".into())
    })
    .unwrap();

    s.f.ctx
        .store
        .write(|tx| {
            task_ops::move_to(tx, &s.card, "in_progress", "user", None, None, None)?;
            task_ops::comment(tx, &s.card, "Re-take screenshot", "user")
        })
        .unwrap();
    let msg = run_sync(&s.f.ctx);
    assert!(msg.contains(&format!("; re-opened {}", s.card)), "{msg}");
    let row = s.f.worker_row(s.worker);
    assert_eq!(
        (row.state, row.ended, row.released_by),
        (WorkerState::Running, None, None)
    );
    let sent: Vec<_> =
        s.f.fake
            .calls()
            .into_iter()
            .filter(|c| c.contains("agent send"))
            .collect();
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0].contains("--prompt Message from the human (via the board): Re-take screenshot"),
        "{}",
        sent[0]
    );
    let texts: Vec<String> = s.f.comments(&s.card).into_iter().map(|c| c.1).collect();
    assert!(
        texts.contains(&reopened_comment("in_progress", "wt-1")),
        "{texts:?}"
    );
    assert_eq!(texts.last().unwrap(), "↪ sent to the worker");

    run_sync(&s.f.ctx);
    assert_eq!(
        s.f.comments(&s.card)
            .iter()
            .filter(|c| c.1.starts_with("↺"))
            .count(),
        1,
        "re-opened once"
    );
}

#[test]
fn a_cleaned_up_worktree_is_not_reopened() {
    let s = setup();
    s.f.ctx
        .store
        .write(|tx| {
            worker_ops::release(tx, s.worker, WorkerState::Done, SYNC_RELEASER, ENDED)?;
            tx.execute(
                "UPDATE workers SET worktree_cleanup='closed' WHERE id=?1",
                [s.worker],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(reopen_returned(&s.f.ctx).unwrap().is_empty());
    assert_eq!(s.f.worker_row(s.worker).state, WorkerState::Done);
}

#[test]
fn a_released_worker_whose_card_is_back_is_returning_until_the_sync() {
    let s = setup();
    let ids = |s: &Setup| -> Vec<String> {
        let rows = s.f.ctx.store.read(returning).unwrap();
        rows.into_iter().map(|w| w.task_id).collect()
    };
    assert!(ids(&s).is_empty(), "a running worker is not returning");
    s.f.ctx
        .store
        .write(|tx| {
            task_ops::move_to(tx, &s.card, "blocked", "claude:T-1", None, None, None)?;
            worker_ops::release(tx, s.worker, WorkerState::Blocked, SYNC_RELEASER, ENDED)
        })
        .unwrap();
    assert!(ids(&s).is_empty(), "the card is still blocked");
    s.f.ctx
        .store
        .write(|tx| task_ops::move_to(tx, &s.card, "in_progress", "user", None, None, None))
        .unwrap();
    assert_eq!(ids(&s), vec![s.card.clone()]);
    s.f.ctx
        .store
        .write(|tx| task_ops::archive(tx, &s.card, true, "user", None))
        .unwrap();
    assert!(ids(&s).is_empty(), "an archived card is not returning");
}
