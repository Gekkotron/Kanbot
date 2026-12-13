//! Comment wakes (T-589, docs/BEHAVIOR.md, A.1.8 step 3): a person's comment on a card whose
//! worker no longer runs wakes the released worker in its worktree, or starts a new one, or
//! waits for the caps, saying so once.

use super::tests::{answer_creates, enabled, se_list};
use super::*;
use crate::autopilot::intake::run_intake;
use crate::autopilot::testutil::Fixture;
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::comment_route::{Autopilot, STARTED};
use crate::domain::worker::WorkerState;
use crate::ext::cmd::CmdOutput;
use crate::store::{task_ops, worker_ops, worker_sync, workers};

pub(super) struct Board {
    pub(super) f: Fixture,
    pub(super) card: String,
    /// The released worker's row.
    pub(super) worker: i64,
    /// Its worktree (a directory on disk).
    pub(super) wt: String,
}

/// A card in `status` whose worker finished and was released, its worktree still on disk,
/// and a project `demo` super.engineering knows. The intake has set its cursor.
pub(super) fn board(status: &str) -> Board {
    board_with(status, |repo| se_list(&[(repo, "se-demo")]))
}

/// [`board`], with `se workspace list` answering `list(repo)`.
pub(super) fn board_with(status: &str, list: impl FnOnce(&str) -> CmdOutput) -> Board {
    let f = Fixture::new();
    enabled(&f);
    let repo = f.project("demo", "normal");
    f.fake.on("/fake/bin/se workspace list", list(&repo));
    let card = f.card_in("demo", "a card", status, "normal");
    let wt_path = f.dir.path().join("kb-t-001-a-card");
    std::fs::create_dir_all(&wt_path).unwrap();
    let wt = wt_path.to_string_lossy().into_owned();
    let worker = f.worker(&card, "demo", WorkerState::Done, Some(&wt));
    f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE workers SET target='t:9', label=?2, released_by='kanban-sync', \
                 ended='2026-12-02T00:00:00+00:00' WHERE id=?1",
                rusqlite::params![worker, format!("{card} a card")],
            )?;
            Ok(())
        })
        .unwrap();
    run_intake(&f.ctx, Autopilot::On).unwrap();
    Board {
        f,
        card,
        worker,
        wt,
    }
}

/// A person comments; the sync's intake queues it.
pub(super) fn say(b: &Board, text: &str) {
    b.f.ctx
        .store
        .write(|tx| task_ops::comment(tx, &b.card, text, "user"))
        .unwrap();
    run_intake(&b.f.ctx, Autopilot::On).unwrap();
}

fn agents_answer(b: &Board, answer: CmdOutput) {
    b.f.fake.on(
        &format!("/fake/bin/se agents list --worktree {}", b.wt),
        answer,
    );
}

pub(super) fn calls(b: &Board, what: &str) -> Vec<String> {
    b.f.fake
        .calls()
        .into_iter()
        .filter(|c| c.contains(what))
        .collect()
}

pub(super) fn autopilot_comments(b: &Board) -> Vec<String> {
    b.f.comments(&b.card)
        .into_iter()
        .filter(|(a, _)| a == AUTOPILOT_ACTOR)
        .map(|(_, t)| t)
        .collect()
}

pub(super) fn waiting(b: &Board) -> Vec<i64> {
    b.f.ctx
        .store
        .read(|c| worker_sync::get(c, &b.card))
        .unwrap()
        .map(|m| m.waiting)
        .unwrap_or_default()
}

#[test]
fn a_released_worker_with_an_idle_agent_is_woken_and_gets_the_comment() {
    let b = board("testing");
    agents_answer(&b, crate::autopilot::sync_fixture::agents("idle", "t:9"));
    b.f.fake.on("/fake/bin/se agent send", CmdOutput::ok("{}"));
    say(&b, "new test results: 2 of 5 fail");

    let r = run_dispatch(&b.f.ctx);

    assert_eq!(r.result, format!("comments: woke {}", b.card));
    let sent = calls(&b, "agent send");
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("--to id:t:9"));
    assert!(sent[0].contains("(it was in Testing; it is back in In progress)"));
    assert!(
        sent[0].contains("Message from the human (via the board): new test results: 2 of 5 fail")
    );
    assert_eq!(b.f.status(&b.card), "in_progress");
    assert_eq!(
        autopilot_comments(&b),
        ["↺ worker woken in kb-t-001-a-card: your comment was sent to it"]
    );
    assert_eq!(b.f.worker_row(b.worker).state, WorkerState::Running);
    assert!(waiting(&b).is_empty());

    run_dispatch(&b.f.ctx);
    assert_eq!(calls(&b, "agent send").len(), 1, "never relayed twice");
    assert_eq!(autopilot_comments(&b).len(), 1);
}

#[test]
fn a_closed_worktree_is_opened_and_a_new_session_gets_the_comment() {
    let b = board("blocked");
    b.f.ctx
        .store
        .write(|tx| {
            worker_ops::record_cleanup(
                tx,
                b.worker,
                &b.wt,
                None,
                "closed",
                "2026-12-03T00:00:00+00:00",
            )
            .map(|_| ())
        })
        .unwrap();
    b.f.fake
        .on("/fake/bin/se worktree open", CmdOutput::ok("{}"));
    agents_answer(&b, CmdOutput::ok(r#"{"response":{"agents":[]}}"#));
    b.f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"t:new"}}"#),
    );
    say(&b, "the API key is in the vault now, try again");

    let r = run_dispatch(&b.f.ctx);

    assert_eq!(r.result, format!("comments: woke {}", b.card));
    let open = calls(&b, "worktree open");
    assert_eq!(open.len(), 1);
    assert!(open[0].contains(&b.wt));
    let launched = calls(&b, "layout run");
    assert_eq!(launched.len(), 1);
    assert!(launched[0].contains(&format!("--worktree {}", b.wt)));
    assert!(launched[0].contains("same worktree and branch"));
    assert!(launched[0].contains("kanban_get"));
    assert!(launched[0].contains("the API key is in the vault now, try again"));
    assert!(calls(&b, "worktree create").is_empty(), "no new worktree");
    assert_eq!(b.f.status(&b.card), "in_progress");
    assert_eq!(
        autopilot_comments(&b),
        [
            "↺ worker woken in kb-t-001-a-card: a new session in the same worktree and branch got your comment"
        ]
    );
    let row = b.f.worker_row(b.worker);
    assert_eq!(row.state, WorkerState::Running);
    assert_eq!(row.target.as_deref(), Some("t:new"));
    assert_eq!(
        row.worktree_cleanup, None,
        "cleaned up afresh after its next release"
    );
}

#[test]
fn a_deleted_worktree_gets_a_new_worker_with_the_comment_in_its_brief() {
    let b = board("testing");
    std::fs::remove_dir_all(&b.wt).unwrap();
    answer_creates(&b.f);
    say(&b, "older remark");
    say(&b, "please also cover the empty list");

    let r = run_dispatch(&b.f.ctx);

    assert_eq!(r.result, format!("comments: started {}", b.card));
    assert_eq!(calls(&b, "worktree create").len(), 1);
    let brief = std::fs::read_to_string(b.f.ctx.cfg.data_dir.join(format!("briefs/{}.md", b.card)))
        .unwrap();
    assert!(brief.contains("Comments from the human on this card"));
    assert!(brief.contains("`kanban_get`"));
    assert!(brief.contains("---\nolder remark\n---\nplease also cover the empty list\n---"));
    assert_eq!(b.f.status(&b.card), "analyst");
    let ours = autopilot_comments(&b);
    assert_eq!(
        ours.first().map(String::as_str),
        Some(crate::autopilot::start::COMMENT_CLAIM)
    );
    assert_eq!(ours.last().map(String::as_str), Some(STARTED));
    assert_eq!(ours.iter().filter(|t| *t == STARTED).count(), 1);
    assert!(waiting(&b).is_empty());
    let current =
        b.f.ctx
            .store
            .read(|c| workers::current(c, &b.card))
            .unwrap()
            .unwrap();
    assert_ne!(current.id, b.worker, "a new row");
    assert_eq!(current.state, WorkerState::Running);
}

#[test]
fn full_caps_queue_the_comment_once_and_it_goes_out_later() {
    let b = board("testing");
    b.f.settings(&[("max_workers_total", 1), ("max_workers_per_project", 1)]);
    let busy = b.f.card_in("demo", "busy", "in_progress", "normal");
    let other =
        b.f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    agents_answer(&b, crate::autopilot::sync_fixture::agents("idle", "t:9"));
    b.f.fake.on("/fake/bin/se agent send", CmdOutput::ok("{}"));
    say(&b, "retest please");

    let r = run_dispatch(&b.f.ctx);
    assert_eq!(r.result, format!("comments: queued {}", b.card));
    run_dispatch(&b.f.ctx);
    assert!(calls(&b, "agent send").is_empty());
    let notes = autopilot_comments(&b);
    assert_eq!(notes.len(), 1, "said once: {notes:?}");
    assert!(notes[0].starts_with("⏳ queued: worker caps full"));
    assert_eq!(b.f.status(&b.card), "testing");
    assert_eq!(waiting(&b).len(), 1, "never dropped");

    // the other worker finishes: a slot opens
    b.f.ctx
        .store
        .write(|tx| {
            worker_ops::release(tx, other, WorkerState::Done, "kanban-sync", "t").map(|_| ())
        })
        .unwrap();
    let r = run_dispatch(&b.f.ctx);
    assert_eq!(r.result, format!("comments: woke {}", b.card));
    assert_eq!(calls(&b, "agent send").len(), 1);
    assert!(calls(&b, "agent send")[0].contains("retest please"));
    assert_eq!(autopilot_comments(&b).len(), 2);
    assert!(waiting(&b).is_empty());
}

#[test]
fn a_load_hold_queues_the_comment() {
    let b = board("uat");
    b.f.load.set(Some(100.0));
    say(&b, "hello");
    let r = run_dispatch(&b.f.ctx);
    assert!(
        r.result
            .starts_with(&format!("comments: queued {}", b.card)),
        "{}",
        r.result
    );
    let notes = autopilot_comments(&b);
    assert_eq!(notes.len(), 1);
    assert!(notes[0].starts_with("⏳ queued: load"), "{notes:?}");
    assert!(b.f.fake.calls().iter().all(|c| !c.contains("agent send")));
}

#[test]
fn a_card_closed_meanwhile_gets_a_note_instead_of_a_wake() {
    let b = board("testing");
    say(&b, "one more thing");
    b.f.ctx
        .store
        .write(|tx| {
            tx.execute("UPDATE tasks SET status='done' WHERE id=?1", [&b.card])
                .map(|_| ())
                .map_err(Into::into)
        })
        .unwrap();
    let r = run_dispatch(&b.f.ctx);
    assert_eq!(r.result, "nothing to start");
    assert_eq!(
        autopilot_comments(&b),
        ["💬 noted, no worker woken: the card is in Done"]
    );
    assert!(waiting(&b).is_empty());
    assert_eq!(b.f.worker_row(b.worker).state, WorkerState::Done);
}

#[test]
fn a_running_worker_is_left_to_the_relay() {
    let b = board("in_progress");
    b.f.ctx
        .store
        .write(|tx| {
            tx.execute("UPDATE workers SET state='running' WHERE id=?1", [b.worker])
                .map(|_| ())
                .map_err(Into::into)
        })
        .unwrap();
    say(&b, "hi");
    let r = run_dispatch(&b.f.ctx);
    assert_eq!(r.result, "nothing to start");
    assert_eq!(waiting(&b).len(), 1, "the relay sends it at the next idle");
}

#[test]
fn the_t491_story_a_comment_on_a_card_moved_out_of_blocked_wakes_its_worker() {
    // the worker blocked the card; the sync released it and closed its worktree
    let b = board("blocked");
    b.f.ctx
        .store
        .write(|tx| {
            tx.execute("UPDATE workers SET state='blocked' WHERE id=?1", [b.worker])?;
            worker_ops::record_cleanup(
                tx,
                b.worker,
                &b.wt,
                None,
                "closed",
                "2026-12-03T00:00:00+00:00",
            )
            .map(|_| ())
        })
        .unwrap();
    agents_answer(&b, CmdOutput::ok(r#"{"response":{"agents":[]}}"#));
    b.f.fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    b.f.fake
        .on("/fake/bin/se worktree open", CmdOutput::ok("{}"));
    b.f.fake.on("/fake/bin/se layout run", CmdOutput::ok("{}"));
    b.f.fake.missing("gh");
    // a person moves it to Testing, then posts new test results
    b.f.ctx
        .store
        .write(|tx| {
            task_ops::move_to(tx, &b.card, "testing", "user", None, None, Some("blocked"))?;
            task_ops::comment(
                tx,
                &b.card,
                "new results: the crash is gone, 1 test still fails",
                "user",
            )
        })
        .unwrap();

    crate::autopilot::sync::run_sync(&b.f.ctx);
    let r = run_dispatch(&b.f.ctx);

    assert_eq!(r.result, format!("comments: woke {}", b.card));
    assert_eq!(b.f.status(&b.card), "in_progress");
    let launched = calls(&b, "layout run");
    assert_eq!(launched.len(), 1);
    assert!(launched[0].contains("(it was in Testing; it is back in In progress)"));
    assert!(launched[0].contains("new results: the crash is gone, 1 test still fails"));
    assert_eq!(b.f.worker_row(b.worker).state, WorkerState::Running);
    assert_eq!(autopilot_comments(&b).len(), 1);
    // the next passes leave it to the running worker: no second wake
    crate::autopilot::sync::run_sync(&b.f.ctx);
    run_dispatch(&b.f.ctx);
    assert_eq!(calls(&b, "layout run").len(), 1);
}
