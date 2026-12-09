use super::*;
use crate::autopilot::testutil::Fixture;
use crate::domain::worker::WorkerState;
use crate::ext::cmd::CmdOutput;
use crate::store::worker_ops;

const NOW: &str = "2026-12-08T10:00:00+00:00";
const LATER: &str = "2026-12-08T12:00:00+00:00";

struct Case {
    f: Fixture,
    card: String,
    worker: i64,
    wt: String,
}

/// A released worker on a card in `status`, its worktree a real directory, and a fake
/// `se workspace list` with the primary checkout and that worktree.
fn case(status: &str, pr: &str, local: (i64, i64)) -> Case {
    let f = Fixture::new();
    let repo = f.project("demo", "normal");
    let card = f.card_in("demo", "a card", status, "normal");
    let wt = f.dir.path().join("wt-1");
    std::fs::create_dir_all(&wt).unwrap();
    let wt = wt.to_string_lossy().into_owned();
    let worker = f.worker(&card, "demo", WorkerState::Done, Some(&wt));
    let list = serde_json::json!({"workspaces": [
        {"id": "w0", "project_id": "p1", "path": repo, "is_primary": true},
        {"id": "w1", "project_id": "p1", "path": wt, "worktree": "wt-1",
         "pr": {"state": pr}, "local": {"uncommitted": local.0, "unpushed": local.1}},
    ]});
    f.fake.on(
        "/fake/bin/se workspace list",
        CmdOutput::ok(list.to_string()),
    );
    Case {
        f,
        card,
        worker,
        wt,
    }
}

fn run(c: &Case, now: &str) -> Vec<(String, String, String)> {
    cleanup_released(&c.f.ctx, &c.f.ctx.gh(), now).unwrap()
}

#[test]
fn a_done_merged_clean_worktree_is_deleted_and_commented() {
    let c = case("done", "MERGED", (0, 0));
    c.f.fake
        .on("/fake/bin/se worktree delete w1", CmdOutput::ok("{}"));
    let out = run(&c, NOW);
    assert_eq!(out, [(c.card.clone(), "wt-1".into(), "deleted".into())]);
    let row = c.f.worker_row(c.worker);
    assert_eq!(row.worktree_cleanup.as_deref(), Some("deleted"));
    assert_eq!(row.cleanup_checked.as_deref(), Some(NOW));
    let comments = c.f.comments(&c.card);
    assert_eq!(
        comments.last().unwrap(),
        &(
            "agent:kanban-sync".to_string(),
            "worktree wt-1 deleted".to_string()
        )
    );
    assert!(run(&c, LATER).is_empty(), "deleted is final");
}

#[test]
fn a_blocked_card_is_closed_not_deleted_and_rechecked_quietly() {
    let c = case("blocked", "OPEN", (0, 0));
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    let out = run(&c, NOW);
    assert_eq!(out[0].2, "closed");
    assert_eq!(
        c.f.comments(&c.card).last().unwrap().1,
        "worktree wt-1 closed, files kept on disk: card blocked"
    );
    let calls = c.f.fake.calls().len();
    // within the hour: not pending
    assert!(run(&c, "2026-12-08T10:30:00+00:00").is_empty());
    assert_eq!(c.f.fake.calls().len(), calls);
    // an hour later: checked again, same result, no se close and no new comment
    assert!(run(&c, LATER).is_empty());
    assert_eq!(
        c.f.fake
            .calls()
            .iter()
            .filter(|l| l.contains("worktree close"))
            .count(),
        1
    );
    assert_eq!(
        c.f.comments(&c.card)
            .iter()
            .filter(|(_, t)| t.contains("closed"))
            .count(),
        1
    );
    assert_eq!(
        c.f.worker_row(c.worker).cleanup_checked.as_deref(),
        Some(LATER)
    );
}

#[test]
fn a_closed_worktree_is_deleted_once_the_card_is_done_and_merged() {
    let c = case("blocked", "MERGED", (0, 0));
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    c.f.fake
        .on("/fake/bin/se worktree delete w1", CmdOutput::ok("{}"));
    run(&c, NOW);
    c.f.ctx
        .store
        .write(|tx| crate::store::task_ops::move_to(tx, &c.card, "done", "user", None, None, None))
        .unwrap();
    let out = run(&c, LATER);
    assert_eq!(out[0].2, "deleted");
}

#[test]
fn unmerged_or_dirty_done_cards_are_closed_with_the_reason() {
    let c = case("done", "OPEN", (0, 0));
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    c.f.fake
        .on("gh pr view", CmdOutput::ok(r#"{"state":"OPEN"}"#));
    run(&c, NOW);
    assert!(
        c.f.comments(&c.card)
            .last()
            .unwrap()
            .1
            .ends_with("PR not merged")
    );

    let d = case("done", "MERGED", (2, 0));
    d.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    run(&d, NOW);
    assert!(
        d.f.comments(&d.card)
            .last()
            .unwrap()
            .1
            .ends_with("uncommitted or unpushed work")
    );
}

#[test]
fn github_decides_when_the_item_does_not_know_the_pr() {
    let c = case("done", "", (0, 0));
    c.f.ctx
        .store
        .write(|tx| {
            crate::store::task_ops::add_link(tx, &c.card, "pr", "https://github.com/o/r/pull/4")
        })
        .unwrap();
    c.f.fake.on(
        "gh pr view https://github.com/o/r/pull/4 --json state",
        CmdOutput::ok(r#"{"state":"MERGED"}"#),
    );
    c.f.fake
        .on("/fake/bin/se worktree delete w1", CmdOutput::ok("{}"));
    assert_eq!(run(&c, NOW)[0].2, "deleted");
}

#[test]
fn a_refused_delete_closes_instead() {
    let c = case("done", "MERGED", (0, 0));
    c.f.fake.on(
        "/fake/bin/se worktree delete w1",
        CmdOutput::fail(2, "locked"),
    );
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    assert_eq!(run(&c, NOW)[0].2, "closed");
    assert!(
        c.f.comments(&c.card)
            .last()
            .unwrap()
            .1
            .contains("delete refused")
    );
}

#[test]
fn failures_are_commented_and_retried_after_an_hour() {
    let c = case("blocked", "OPEN", (0, 0));
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::fail(1, "boom"));
    assert_eq!(run(&c, NOW)[0].2, "failed");
    assert!(
        c.f.comments(&c.card)
            .last()
            .unwrap()
            .1
            .ends_with(". Clean it up by hand.")
    );
    assert_eq!(
        c.f.worker_row(c.worker).worktree_cleanup.as_deref(),
        Some("failed")
    );
    assert!(run(&c, "2026-12-08T10:10:00+00:00").is_empty());
    assert!(
        run(&c, LATER).is_empty(),
        "same failure again: no new report"
    );
}

#[test]
fn a_worktree_gone_from_disk_is_final_and_silent() {
    let c = case("done", "MERGED", (0, 0));
    std::fs::remove_dir_all(&c.wt).unwrap();
    // se no longer lists it either
    let f = Fixture::new();
    let repo = f.project("demo", "normal");
    let card = f.card_in("demo", "gone", "done", "normal");
    let id = f.worker(&card, "demo", WorkerState::Done, Some("/nonexistent/wt-x"));
    f.fake.on(
        "/fake/bin/se workspace list",
        CmdOutput::ok(
            serde_json::json!({"w": [{"id":"w0","project_id":"p1","path":repo,"is_primary":true}]})
                .to_string(),
        ),
    );
    let out = cleanup_released(&f.ctx, &f.ctx.gh(), NOW).unwrap();
    assert_eq!(out[0].2, "gone");
    assert_eq!(f.worker_row(id).worktree_cleanup.as_deref(), Some("gone"));
    assert!(f.comments(&card).is_empty(), "no comment for gone");
}

#[test]
fn not_final_cards_wait_and_make_no_se_call() {
    let c = case("in_progress", "OPEN", (0, 0));
    assert!(run(&c, NOW).is_empty());
    assert!(c.f.fake.calls().is_empty());
    assert_eq!(c.f.worker_row(c.worker).worktree_cleanup, None);
    // a recorded closed result is re-stamped instead
    c.f.ctx
        .store
        .write(|tx| worker_ops::record_cleanup(tx, c.worker, &c.wt, None, "failed", NOW))
        .unwrap();
    assert!(run(&c, LATER).is_empty());
    assert_eq!(
        c.f.worker_row(c.worker).cleanup_checked.as_deref(),
        Some(LATER)
    );
    assert!(c.f.fake.calls().is_empty());
}

#[test]
fn se_unreachable_is_a_failed_result_with_its_message() {
    let f = Fixture::new();
    f.project("demo", "normal");
    let card = f.card_in("demo", "x", "blocked", "normal");
    f.worker(
        &card,
        "demo",
        WorkerState::Blocked,
        Some("/nonexistent/wt-y"),
    );
    f.fake.missing("/fake/bin/se");
    let out = cleanup_released(&f.ctx, &f.ctx.gh(), NOW).unwrap();
    assert_eq!(out[0].2, "failed");
    assert!(
        f.comments(&card)
            .last()
            .unwrap()
            .1
            .contains("se not runnable")
    );
}

const NO_UPSTREAM: &str =
    "worktree has a branch (fix/x) with no upstream (push state unverifiable)";
const PR_URL: &str = "https://github.com/o/r/pull/4";

/// A merged, clean worktree whose delete is refused for a missing upstream.
fn no_upstream_case(status: &str) -> Case {
    let c = case(status, "MERGED", (0, 0));
    c.f.ctx
        .store
        .write(|tx| crate::store::task_ops::add_link(tx, &c.card, "pr", PR_URL))
        .unwrap();
    c.f.fake.on(
        "/fake/bin/se worktree delete w1 --force",
        CmdOutput::ok("{}"),
    );
    c.f.fake.on(
        "/fake/bin/se worktree delete w1",
        CmdOutput::fail(2, NO_UPSTREAM),
    );
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    c
}

fn forced(c: &Case) -> bool {
    c.f.fake.calls().iter().any(|l| l.contains("--force"))
}

#[test]
fn no_upstream_with_head_at_the_pr_head_is_forced_and_deleted() {
    let c = no_upstream_case("done");
    c.f.fake.on("git -C", CmdOutput::ok("abcdef1234567890\n"));
    c.f.fake.on(
        "gh pr view",
        CmdOutput::ok(r#"{"headRefOid":"abcdef1234567890"}"#),
    );
    assert_eq!(run(&c, NOW)[0].2, "deleted");
    assert!(forced(&c));
    assert_eq!(
        c.f.comments(&c.card).last().unwrap().1,
        "worktree wt-1 deleted"
    );
}

#[test]
fn no_upstream_with_a_different_head_is_not_forced() {
    let c = no_upstream_case("done");
    c.f.fake.on("git -C", CmdOutput::ok("1111111122222222\n"));
    c.f.fake.on(
        "gh pr view",
        CmdOutput::ok(r#"{"headRefOid":"9999999988888888"}"#),
    );
    assert_eq!(run(&c, NOW)[0].2, "closed");
    assert!(!forced(&c));
    let text = c.f.comments(&c.card).last().unwrap().1.clone();
    assert!(
        text.contains("not forced: HEAD 11111111 is not the PR head 99999999"),
        "{text}"
    );
}

#[test]
fn no_upstream_with_a_gh_or_git_error_is_not_forced() {
    let c = no_upstream_case("done");
    c.f.fake.on("git -C", CmdOutput::ok("abcdef12\n"));
    c.f.fake
        .on("gh pr view", CmdOutput::fail(1, "network down"));
    assert_eq!(run(&c, NOW)[0].2, "closed");
    assert!(!forced(&c));

    let d = no_upstream_case("done");
    d.f.fake.on("git -C", CmdOutput::fail(128, "not a repo"));
    assert_eq!(run(&d, NOW)[0].2, "closed");
    assert!(!forced(&d));
}

#[test]
fn another_refusal_is_never_forced() {
    let c = case("done", "MERGED", (0, 0));
    c.f.fake.on(
        "/fake/bin/se worktree delete w1",
        CmdOutput::fail(2, "worktree has uncommitted changes"),
    );
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    assert_eq!(run(&c, NOW)[0].2, "closed");
    assert!(!forced(&c));
    assert!(
        !c.f.fake
            .calls()
            .iter()
            .any(|l| l.contains("rev-parse") || l.contains("headRefOid"))
    );
}

#[test]
fn the_hourly_recheck_deletes_a_closed_worktree_that_now_qualifies() {
    let c = no_upstream_case("blocked");
    c.f.fake.on("git -C", CmdOutput::ok("abcdef12\n"));
    c.f.fake
        .on("gh pr view", CmdOutput::ok(r#"{"headRefOid":"abcdef12"}"#));
    // first seen while the card was blocked: closed
    c.f.ctx
        .store
        .write(|tx| {
            crate::store::task_ops::move_to(tx, &c.card, "blocked", "user", None, None, None)
        })
        .unwrap();
    assert_eq!(run(&c, NOW)[0].2, "closed");
    assert!(!forced(&c));
    // the card is done now
    c.f.ctx
        .store
        .write(|tx| crate::store::task_ops::move_to(tx, &c.card, "done", "user", None, None, None))
        .unwrap();
    assert_eq!(run(&c, LATER)[0].2, "deleted");
    assert!(forced(&c));
    assert_eq!(
        c.f.worker_row(c.worker).worktree_cleanup.as_deref(),
        Some("deleted")
    );
}
