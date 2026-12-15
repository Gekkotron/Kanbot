//! Worktree cleanup of a Done card that has no PR (docs/BEHAVIOR.md, A.1.7): deleted when
//! clean and HEAD is on the target branch, else closed with the reason.

use super::tests::{Case, NOW, case, run};
use crate::ext::cmd::CmdOutput;

/// The `git` answer for "commits HEAD has that the target branch does not" in a worktree.
fn commits_not_on_target(c: &Case, n: &str) {
    c.f.fake.on(
        &format!("git -C {} rev-list --count origin/main..HEAD", c.wt),
        CmdOutput::ok(format!("{n}\n")),
    );
}

#[test]
fn a_done_card_without_a_pr_on_the_target_branch_is_deleted() {
    let c = case("done", "", (0, 0));
    commits_not_on_target(&c, "0");
    c.f.fake
        .on("/fake/bin/se worktree delete w1", CmdOutput::ok("{}"));
    assert_eq!(run(&c, NOW)[0].2, "deleted");
    assert_eq!(
        c.f.comments(&c.card).last().unwrap().1,
        "worktree wt-1 deleted"
    );
}

#[test]
fn a_done_card_without_a_pr_and_commits_off_the_target_is_closed_with_why() {
    let c = case("done", "", (0, 0));
    commits_not_on_target(&c, "2");
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    assert_eq!(run(&c, NOW)[0].2, "closed");
    assert!(
        c.f.comments(&c.card)
            .last()
            .unwrap()
            .1
            .ends_with("closed, files kept on disk: no PR and unmerged commits")
    );
    assert!(
        !c.f.fake
            .calls()
            .iter()
            .any(|l| l.contains("worktree delete"))
    );
}

#[test]
fn a_done_card_without_a_pr_and_a_dirty_tree_is_closed_with_why() {
    let c = case("done", "", (1, 0));
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    assert_eq!(run(&c, NOW)[0].2, "closed");
    assert!(
        c.f.comments(&c.card)
            .last()
            .unwrap()
            .1
            .ends_with("closed, files kept on disk: no PR and uncommitted work")
    );
}

#[test]
fn a_done_card_without_a_pr_whose_git_check_fails_is_closed_with_why() {
    // no rev-list answer: git cannot run, so the files are kept
    let c = case("done", "", (0, 0));
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    assert_eq!(run(&c, NOW)[0].2, "closed");
    assert!(
        c.f.comments(&c.card)
            .last()
            .unwrap()
            .1
            .contains("no PR and git could not check the commits")
    );
    assert!(
        !c.f.fake
            .calls()
            .iter()
            .any(|l| l.contains("worktree delete"))
    );
}

#[test]
fn a_no_pr_delete_refused_for_no_upstream_is_forced_when_on_the_target() {
    let c = case("done", "", (0, 0));
    commits_not_on_target(&c, "0");
    c.f.fake.on(
        "/fake/bin/se worktree delete w1 --force",
        CmdOutput::ok("{}"),
    );
    c.f.fake.on(
        "/fake/bin/se worktree delete w1",
        CmdOutput::fail(
            2,
            "worktree has a branch (fix/x) with no upstream (push state unverifiable)",
        ),
    );
    assert_eq!(run(&c, NOW)[0].2, "deleted");
    assert!(c.f.fake.calls().iter().any(|l| l.contains("--force")));
}
