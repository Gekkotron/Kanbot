//! A cleanup that fails on a transient `se` error is retried quietly before it asks for a
//! hand cleanup (docs/BEHAVIOR.md, A.1.7).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use super::tests::{NOW, case, run};
use crate::autopilot::cleanup_retry::MAX_TRIES;
use crate::autopilot::testutil::Fixture;
use crate::domain::worker::WorkerState;
use crate::ext::cmd::CmdOutput;

const SOCKET: &str = "could not configure socket: Invalid argument (os error 22)";

/// `at` minutes after [`NOW`].
fn at(minutes: i64) -> String {
    let t = crate::domain::time::parse_iso(NOW).unwrap() + chrono::Duration::minutes(minutes);
    crate::domain::time::format_iso(t)
}

fn by_hand(comments: &[(String, String)]) -> usize {
    comments
        .iter()
        .filter(|(_, t)| t.ends_with("Clean it up by hand."))
        .count()
}

/// `se` answers `fail` for the first `n` calls, then `ok`.
fn flaky(
    n: u32,
    fail: CmdOutput,
    ok: CmdOutput,
) -> impl Fn(&crate::ext::cmd::CmdSpec) -> CmdOutput {
    let count = Arc::new(AtomicU32::new(0));
    move |_| {
        if count.fetch_add(1, Ordering::SeqCst) < n {
            fail.clone()
        } else {
            ok.clone()
        }
    }
}

#[test]
fn a_transient_workspace_list_failure_is_retried_then_deletes_without_a_by_hand_comment() {
    let f = Fixture::new();
    let repo = f.project("demo", "normal");
    let card = f.card_in("demo", "a card", "done", "normal");
    let wt = f.dir.path().join("wt-1");
    std::fs::create_dir_all(&wt).unwrap();
    let wt = wt.to_string_lossy().into_owned();
    let worker = f.worker(&card, "demo", WorkerState::Done, Some(&wt));
    let list = serde_json::json!({"workspaces": [
        {"id": "w0", "project_id": "p1", "path": repo, "is_primary": true},
        {"id": "w1", "project_id": "p1", "path": wt, "worktree": "wt-1",
         "pr": {"state": "MERGED"}, "local": {"uncommitted": 0, "unpushed": 0}},
    ]});
    f.fake.on_fn(
        "/fake/bin/se workspace list",
        flaky(
            1,
            CmdOutput::fail(4, SOCKET),
            CmdOutput::ok(list.to_string()),
        ),
    );
    f.fake
        .on("/fake/bin/se worktree delete w1", CmdOutput::ok("{}"));
    let sweep = |now: &str| cleanup_released_at(&f, now);

    assert!(sweep(NOW).is_empty(), "a transient failure is not reported");
    assert_eq!(f.worker_row(worker).worktree_cleanup, None, "not recorded");
    assert!(f.comments(&card).is_empty());
    // the next sweep, a minute later, is inside the back-off: no se call
    let calls = f.fake.calls().len();
    assert!(sweep(&at(1)).is_empty());
    assert_eq!(f.fake.calls().len(), calls);
    // after the back-off it is tried again, and deleted
    let out = sweep(&at(2));
    assert_eq!(out, [(card.clone(), "wt-1".into(), "deleted".into())]);
    assert_eq!(
        f.worker_row(worker).worktree_cleanup.as_deref(),
        Some("deleted")
    );
    let comments = f.comments(&card);
    assert_eq!(by_hand(&comments), 0);
    assert_eq!(comments.last().unwrap().1, "worktree wt-1 deleted");
}

fn cleanup_released_at(f: &Fixture, now: &str) -> Vec<(String, String, String)> {
    super::cleanup_released(&f.ctx, &f.ctx.gh(), now, &[]).unwrap()
}

#[test]
fn a_transient_delete_failure_is_retried_not_closed() {
    let c = case("done", "MERGED", (0, 0));
    c.f.fake.on_fn(
        "/fake/bin/se worktree delete w1",
        flaky(1, CmdOutput::fail(4, SOCKET), CmdOutput::ok("{}")),
    );
    assert!(run(&c, NOW).is_empty());
    assert!(
        !c.f.fake
            .calls()
            .iter()
            .any(|l| l.contains("worktree close")),
        "a transient delete error does not fall through to close"
    );
    assert_eq!(run(&c, &at(2))[0].2, "deleted");
    assert_eq!(by_hand(&c.f.comments(&c.card)), 0);
}

#[test]
fn a_cleanup_that_keeps_failing_transiently_asks_for_a_hand_cleanup_once() {
    let c = case("done", "MERGED", (0, 0));
    c.f.fake.on(
        "/fake/bin/se worktree delete w1",
        CmdOutput::fail(4, "could not verify app instance"),
    );
    let mut reported = Vec::new();
    for minute in 0..40 {
        reported.extend(run(&c, &at(minute)));
    }
    let deletes =
        c.f.fake
            .calls()
            .iter()
            .filter(|l| l.contains("worktree delete"))
            .count();
    assert_eq!(
        deletes, MAX_TRIES as usize,
        "tried {MAX_TRIES} times, with back-off"
    );
    assert_eq!(reported.len(), 1);
    assert_eq!(reported[0].2, "failed");
    let comments = c.f.comments(&c.card);
    assert_eq!(by_hand(&comments), 1);
    assert!(
        comments
            .last()
            .unwrap()
            .1
            .contains(&format!("tried {MAX_TRIES} times")),
        "{comments:?}"
    );
    assert_eq!(
        c.f.worker_row(c.worker).worktree_cleanup.as_deref(),
        Some("failed")
    );
}

#[test]
fn a_dirty_worktree_is_still_closed_and_commented_at_once() {
    let c = case("done", "MERGED", (1, 0));
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    assert_eq!(run(&c, NOW)[0].2, "closed");
    assert_eq!(
        c.f.comments(&c.card).last().unwrap().1,
        "worktree wt-1 closed, files kept on disk: uncommitted or unpushed work"
    );
}

#[test]
fn a_non_transient_failure_still_asks_for_a_hand_cleanup_at_once() {
    let c = case("blocked", "OPEN", (0, 0));
    c.f.fake.on(
        "/fake/bin/se worktree close w1",
        CmdOutput::fail(1, "worktree is locked"),
    );
    assert_eq!(run(&c, NOW)[0].2, "failed");
    assert_eq!(by_hand(&c.f.comments(&c.card)), 1);
}
