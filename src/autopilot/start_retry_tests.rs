//! A launch that fails after the worktree exists: which errors are tried again, and when the
//! tries stop (docs/BEHAVIOR.md, A.1.8, step 4, "On failure of step two").

use super::tests::{Case, case, created, rows, start};
use super::*;
use crate::autopilot::launch::LAUNCH_TRIES;
use crate::ext::cmd::CmdOutput;
use crate::store::settings;

const SOCKET: &str = "could not configure socket: Invalid argument (os error 22)";

/// A card claimed by a running autopilot: the tries stop once it is turned off.
fn case_on(title: &str) -> Case {
    let c = case(title);
    c.f.ctx
        .store
        .write(|tx| settings::update_settings(tx, &[("autopilot_enabled", 1)]))
        .unwrap();
    c
}

fn launched(c: &Case) {
    c.f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"terminal:9"}}"#),
    );
}

fn calls_with(c: &Case, what: &str) -> usize {
    c.f.fake.calls().iter().filter(|l| l.contains(what)).count()
}

/// `se` killed by the timeout, whatever it did before.
fn timed_out() -> CmdOutput {
    CmdOutput {
        code: None,
        timed_out: true,
        ..Default::default()
    }
}

fn block_comment(c: &Case) -> String {
    c.f.comments(&c.cand.card_id)
        .into_iter()
        .map(|(_, t)| t)
        .rfind(|t| t.contains("did not start"))
        .expect("a block comment")
}

#[test]
fn a_launch_that_timed_out_after_starting_the_agent_keeps_that_agent() {
    let c = case_on("Slow");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake.on("/fake/bin/se layout run", timed_out());
    let label = format!("{} Slow", c.cand.card_id);
    c.f.fake.on(
        "/fake/bin/se agents list",
        CmdOutput::ok(
            serde_json::json!({"response": {"agents": [{"state": "working",
                "stable_target_id": "terminal:7", "provider_key": "claude", "label": label}]}})
            .to_string(),
        ),
    );
    c.f.fake.on("git -C", CmdOutput::ok("main\n"));
    let out = start(&c);
    assert!(matches!(out, Start::Started(_)), "{out:?}");
    assert_eq!(calls_with(&c, "layout run"), 1, "no second agent");
    assert!(
        c.f.fake
            .calls()
            .iter()
            .any(|l| l.contains(&format!("agents list --worktree {}", c.wt)))
    );
    let row = &rows(&c)[0];
    assert_eq!(row.state, WorkerState::Running);
    assert_eq!(row.target.as_deref(), Some("terminal:7"));
    assert_eq!(c.f.status(&c.cand.card_id), "analyst");
}

#[test]
fn a_launch_that_timed_out_without_an_agent_blocks_the_card_after_one_try() {
    let c = case_on("Slow");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake.on("/fake/bin/se layout run", timed_out());
    c.f.fake.on(
        "/fake/bin/se agents list",
        CmdOutput::ok(r#"{"response":{"agents":[]}}"#),
    );
    let out = start(&c);
    assert!(matches!(out, Start::HalfStarted(_)), "{out:?}");
    assert_eq!(calls_with(&c, "layout run"), 1);
    assert_eq!(c.f.status(&c.cand.card_id), "blocked");
    let comment = block_comment(&c);
    assert!(comment.contains("timed out"), "{comment}");
    assert!(comment.contains("not tried again"), "{comment}");
    assert_eq!(rows(&c)[0].worktree.as_deref(), Some(c.wt.as_str()));
}

#[test]
fn a_launch_that_timed_out_is_not_retried_when_the_agents_cannot_be_read() {
    let c = case_on("Slow");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake.on("/fake/bin/se layout run", timed_out());
    c.f.fake
        .on("/fake/bin/se agents list", CmdOutput::fail(4, SOCKET));
    assert!(matches!(start(&c), Start::HalfStarted(_)));
    assert_eq!(calls_with(&c, "layout run"), 1);
    assert_eq!(c.f.status(&c.cand.card_id), "blocked");
}

/// The launch fails with a socket error after `change` ran on the store, as if a person
/// acted while `se` ran.
fn fail_after(c: &Case, change: impl Fn(&rusqlite::Connection) + Send + Sync + 'static) {
    let store = c.f.ctx.store.clone();
    c.f.fake.on_fn("/fake/bin/se layout run", move |_| {
        store
            .write(|tx| {
                change(tx);
                Ok(())
            })
            .unwrap();
        CmdOutput::fail(4, SOCKET)
    });
}

#[test]
fn a_card_moved_during_the_wait_is_not_tried_again() {
    let c = case_on("Moved");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    let id = c.cand.card_id.clone();
    fail_after(&c, move |tx| {
        tx.execute("UPDATE tasks SET status='backlog' WHERE id=?1", [&id])
            .unwrap();
    });
    let out = start(&c);
    assert!(matches!(out, Start::HalfStarted(_)), "{out:?}");
    assert_eq!(calls_with(&c, "layout run"), 1);
    assert_eq!(
        c.f.status(&c.cand.card_id),
        "backlog",
        "left where it was put"
    );
    let row = &rows(&c)[0];
    assert_eq!(row.state, WorkerState::Blocked);
    assert_eq!(row.worktree.as_deref(), Some(c.wt.as_str()));
}

#[test]
fn a_pause_during_the_wait_stops_the_tries() {
    let c = case_on("Paused");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    fail_after(&c, |tx| settings::set_paused(tx, true).unwrap());
    assert!(matches!(start(&c), Start::HalfStarted(_)));
    assert_eq!(calls_with(&c, "layout run"), 1);
    assert_eq!(c.f.status(&c.cand.card_id), "blocked");
    let comment = block_comment(&c);
    assert!(comment.contains(SOCKET), "{comment}");
    assert!(comment.contains("paused"), "{comment}");
}

#[test]
fn turning_the_autopilot_off_during_the_wait_stops_the_tries() {
    let c = case_on("Off");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    fail_after(&c, |tx| {
        settings::update_settings(tx, &[("autopilot_enabled", 0)]).unwrap()
    });
    assert!(matches!(start(&c), Start::HalfStarted(_)));
    assert_eq!(calls_with(&c, "layout run"), 1);
    assert!(block_comment(&c).contains("turned off"));
}

#[test]
fn a_transient_launch_failure_is_retried_in_the_same_worktree() {
    let c = case_on("Hiccup");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake
        .once("/fake/bin/se layout run", CmdOutput::fail(4, SOCKET));
    launched(&c);
    c.f.fake.on("git -C", CmdOutput::ok("main\n"));
    let out = start(&c);
    assert!(matches!(out, Start::Started(_)), "{out:?}");
    assert_eq!(calls_with(&c, "worktree create"), 1, "no second worktree");
    let runs: Vec<String> =
        c.f.fake
            .calls()
            .into_iter()
            .filter(|l| l.contains("layout run"))
            .collect();
    assert_eq!(runs.len(), 2);
    let here = format!("--worktree {} ", c.wt);
    assert!(runs.iter().all(|r| r.contains(&here)), "{runs:?}");
    let id = &c.cand.card_id;
    assert_eq!(c.f.status(id), "analyst");
    assert!(
        c.f.comments(id)
            .iter()
            .all(|(_, t)| !t.contains("did not start")),
        "no block comment"
    );
    let row = &rows(&c)[0];
    assert_eq!(row.state, WorkerState::Running);
    assert_eq!(row.worktree.as_deref(), Some(c.wt.as_str()));
}

#[test]
fn transient_launch_failures_block_the_card_once_after_the_last_try() {
    let c = case_on("Hiccups");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake
        .on("/fake/bin/se layout run", CmdOutput::fail(4, SOCKET));
    let out = start(&c);
    assert!(matches!(out, Start::HalfStarted(_)), "{out:?}");
    assert_eq!(calls_with(&c, "layout run"), LAUNCH_TRIES as usize);
    assert_eq!(calls_with(&c, "worktree create"), 1);
    let id = &c.cand.card_id;
    assert_eq!(c.f.status(id), "blocked");
    let blocks: Vec<String> =
        c.f.comments(id)
            .into_iter()
            .map(|(_, t)| t)
            .filter(|t| t.contains("did not start"))
            .collect();
    assert_eq!(blocks.len(), 1, "{blocks:?}");
    assert!(blocks[0].contains(SOCKET), "{}", blocks[0]);
    assert!(
        blocks[0].contains(&format!("{LAUNCH_TRIES} tries")),
        "{}",
        blocks[0]
    );
    let row = &rows(&c)[0];
    assert_eq!(row.state, WorkerState::Blocked);
    assert_eq!(row.worktree.as_deref(), Some(c.wt.as_str()));
}

#[test]
fn a_non_transient_launch_failure_blocks_after_one_try() {
    let c = case_on("Half started");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::fail(2, "no such provider"),
    );
    assert!(matches!(start(&c), Start::HalfStarted(_)));
    assert_eq!(calls_with(&c, "layout run"), 1);
    let comment = c.f.comments(&c.cand.card_id).pop().unwrap().1;
    assert!(!comment.contains("tries"), "{comment}");
}

#[test]
fn a_launch_that_timed_out_does_not_adopt_an_exited_agent_or_another_tab() {
    let c = case_on("Slow");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake.on("/fake/bin/se layout run", timed_out());
    let label = format!("{} Slow", c.cand.card_id);
    c.f.fake.on(
        "/fake/bin/se agents list",
        CmdOutput::ok(
            serde_json::json!({"response": {"agents": [
                {"state": "exited", "stable_target_id": "terminal:old",
                    "provider_key": "claude", "label": label},
                {"state": "idle", "stable_target_id": "terminal:tab", "provider_key": "claude"}
            ]}})
            .to_string(),
        ),
    );
    let out = start(&c);
    assert!(matches!(out, Start::HalfStarted(_)), "{out:?}");
    assert_eq!(calls_with(&c, "layout run"), 1, "never launched twice");
    assert_eq!(c.f.status(&c.cand.card_id), "blocked");
    let comment = block_comment(&c);
    assert!(
        comment.contains("no running agent of this card in the worktree; not tried again"),
        "{comment}"
    );
    let row = &rows(&c)[0];
    assert_eq!(row.state, WorkerState::Blocked);
    assert_eq!(row.target, None);
}

#[test]
fn a_timed_out_text_from_se_itself_is_retried_as_transient() {
    let c = case_on("Socket");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake.once(
        "/fake/bin/se layout run",
        CmdOutput::fail(4, "could not reach the app socket: connection timed out"),
    );
    launched(&c);
    c.f.fake.on("git -C", CmdOutput::ok("main\n"));
    let out = start(&c);
    assert!(matches!(out, Start::Started(_)), "{out:?}");
    assert_eq!(calls_with(&c, "layout run"), 2);
    assert_eq!(calls_with(&c, "agents list"), 0, "nothing to adopt");
    assert_eq!(rows(&c)[0].state, WorkerState::Running);
}

#[test]
fn the_reason_is_kept_as_a_comment_when_the_card_was_moved_meanwhile() {
    let c = case_on("Moved");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    let id = c.cand.card_id.clone();
    fail_after(&c, move |tx| {
        tx.execute("UPDATE tasks SET status='backlog' WHERE id=?1", [&id])
            .unwrap();
    });
    assert!(matches!(start(&c), Start::HalfStarted(_)));
    assert_eq!(c.f.status(&c.cand.card_id), "backlog");
    let comment = block_comment(&c);
    assert!(comment.contains(SOCKET), "{comment}");
    assert!(comment.contains("the card moved to backlog"), "{comment}");
}
