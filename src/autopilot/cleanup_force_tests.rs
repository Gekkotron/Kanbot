use super::tests::{Case, LATER, NOW, case, run};
use crate::ext::cmd::CmdOutput;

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

#[test]
fn no_upstream_matches_any_of_the_cards_prs() {
    // An older merged PR linked first (another head), the worktree's own PR second.
    let c = no_upstream_case("done");
    c.f.ctx
        .store
        .write(|tx| {
            crate::store::task_ops::add_link(tx, &c.card, "pr", "https://github.com/o/r/pull/9")
        })
        .unwrap();
    c.f.fake.on("git -C", CmdOutput::ok("abcdef1234567890\n"));
    c.f.fake.on(
        &format!("gh pr view {PR_URL}"),
        CmdOutput::ok(r#"{"headRefOid":"1111111122222222"}"#),
    );
    c.f.fake.on(
        "gh pr view https://github.com/o/r/pull/9",
        CmdOutput::ok(r#"{"headRefOid":"abcdef1234567890"}"#),
    );
    assert_eq!(run(&c, NOW)[0].2, "deleted");
    assert!(forced(&c));
}
