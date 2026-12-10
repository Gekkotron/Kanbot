//! Start, merge and gate paths of the review runner, with a fake board, clock, gh, git and
//! claude.

use serde_json::json;

use crate::review::Mode;
use crate::review::flow::EXIT_RETRY_LATER;
use crate::review::testutil::*;

fn blocked(h: &Harness, reason: &str) {
    assert_eq!(
        h.moves(),
        [(
            "blocked".to_string(),
            reason.to_string(),
            "testing".to_string()
        )]
    );
}

#[test]
fn a_clean_green_pr_is_merged_and_the_checkout_removed() {
    let h = Harness::new();
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(h.comments(), ["🔍 review round 1: clean"]);
    assert_eq!(
        h.moves(),
        [(
            "done".to_string(),
            "✅ merged #7 at sha1aaa".to_string(),
            "testing".to_string()
        )]
    );
    let calls = h.calls();
    assert!(calls.contains(&format!(
        "gh pr merge {URL} --merge --match-head-commit sha1aaaaaaa"
    )));
    assert!(calls.contains(
        &"git -C /repo fetch origin +refs/heads/feat/x:refs/remotes/origin/feat/x".to_string()
    ));
    assert!(
        calls
            .iter()
            .any(|c| c.starts_with("git -C /repo worktree add --detach ")
                && c.ends_with("/run/wt origin/feat/x"))
    );
    let n = calls.len();
    assert!(calls[n - 2].starts_with("git -C /repo worktree remove --force "));
    assert_eq!(calls[n - 1], "git -C /repo worktree prune");
}

#[test]
fn the_repo_method_preference_is_honoured() {
    let mut h = Harness::new();
    h.cfg.merge_method = Some("squash".into());
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.called("--squash"), 1);
    let mut h = Harness::new();
    h.cfg.merge_method = Some("merge".into());
    h.world().methods = r#"{"allow_merge_commit":false,"allow_squash_merge":true}"#.into();
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.called("--squash"), 1);
}

#[test]
fn a_pr_with_no_checks_is_merged_in_both_modes() {
    // A repo without CI (T-518): the sweep starts the auto review only after the PR has
    // reported no checks for 10 minutes, so the runner takes `none` as it finds it.
    for mode in [Mode::Button, Mode::Auto] {
        let h = Harness::new();
        h.world().checks = ["[]".to_string()].into();
        assert_eq!(h.run(mode), 0);
        assert_eq!(h.moves()[0].0, "done", "{mode:?}");
        assert_eq!(h.called("gh pr merge https"), 1);
    }
}

#[test]
fn a_pr_whose_checks_went_away_is_not_merged() {
    // Checks seen once and then none: not a repo without CI, so never merged as green.
    let h = Harness::new();
    h.world().checks = [PASS, "[]"].map(String::from).into();
    // Read as checks not registered yet: pending until the CI deadline.
    assert_eq!(h.run(Mode::Auto), EXIT_RETRY_LATER);
    assert_eq!(h.called("gh pr merge https"), 0);
    assert!(h.moves().is_empty());
}

#[test]
fn a_card_outside_testing_or_archived_is_left_alone() {
    let h = Harness::new();
    h.set_card(card("done"));
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.comments(), ["review: card is done, not Testing"]);
    assert!(h.moves().is_empty());
    let h = Harness::new();
    let mut c = card("testing");
    c["archived_at"] = json!("2026-12-01T00:00:00+00:00");
    h.set_card(c);
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(
        h.comments(),
        ["review: card is testing (archived), not Testing"]
    );
    assert_eq!(h.called("git -C"), 0);
}

#[test]
fn a_card_without_a_pr_or_with_a_foreign_one_is_refused() {
    let h = Harness::new();
    let mut c = card("testing");
    c["links"] = json!([]);
    h.set_card(c);
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.comments(), ["review: card has no PR"]);

    let h = Harness::new();
    let mut c = card("testing");
    c["links"] = json!([{"type": "pr", "value": "https://github.com/other/r/pull/1"}]);
    h.set_card(c);
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(
        h.comments(),
        ["review: refused, other/r is not owned by bot"]
    );

    let h = Harness::new();
    let mut c = card("testing");
    c["links"] = json!([{"type": "pr", "value": "https://example.com/x"}]);
    h.set_card(c);
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(
        h.comments(),
        ["review: refused, https://example.com/x is not owned by bot"]
    );
}

#[test]
fn the_owner_check_ignores_case_and_the_agent_status_pr_wins() {
    let h = Harness::new();
    let mut c = card("testing");
    c["agent"] = json!({"pr_url": "https://github.com/BOT/r/pull/7"});
    c["links"] = json!([{"type": "pr", "value": "https://github.com/other/r/pull/1"}]);
    h.set_card(c);
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.moves()[0].0, "done");
}

#[test]
fn auto_mode_stops_when_auto_merge_was_turned_off() {
    let h = Harness::new();
    h.script_projects(vec![project(false)]);
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(
        h.comments(),
        ["review: auto-merge was turned off, not merging"]
    );
    assert_eq!(h.called("fetch"), 0);
    assert_eq!(h.called("worktree"), 0);
}

#[test]
fn a_merged_pr_finishes_the_card_and_a_refused_move_only_comments() {
    let h = Harness::new();
    h.world().state = "MERGED".into();
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(
        h.moves(),
        [(
            "done".to_string(),
            "✅ PR #7 was already merged".to_string(),
            "testing".to_string()
        )]
    );
    assert!(h.comments().is_empty());

    let h = Harness::new();
    h.world().state = "MERGED".into();
    *h.board.move_result.lock().unwrap() = Ok(false);
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.comments(), ["✅ PR #7 was already merged"]);

    let h = Harness::new();
    h.world().state = "MERGED".into();
    *h.board.move_result.lock().unwrap() = Err("board down".into());
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(
        h.comments(),
        ["✅ PR #7 was already merged (could not move the card: board down)"]
    );
}

#[test]
fn a_closed_pr_blocks_and_a_draft_only_comments() {
    let h = Harness::new();
    h.world().state = "CLOSED".into();
    assert_eq!(h.run(Mode::Button), 0);
    blocked(&h, "review: PR #7 was closed without merging");
    let h = Harness::new();
    h.world().draft = true;
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.comments(), ["review: PR #7 is a draft, nothing to do"]);
    assert!(h.moves().is_empty());
}

#[test]
fn setup_problems_block_the_card() {
    let h = Harness::new();
    h.script_projects(vec![
        json!({"id": "proj", "path": null, "auto_merge": true}),
    ]);
    assert_eq!(h.run(Mode::Button), 0);
    blocked(&h, "review: project has no local path");

    let mut h = Harness::new();
    h.cfg.merge_method = Some("rebase".into());
    assert_eq!(h.run(Mode::Button), 0);
    blocked(&h, "review: invalid KANBAN_MERGE_METHOD 'rebase'");

    let h = Harness::new();
    h.world().methods = r#"{"allow_merge_commit":false,"allow_squash_merge":false}"#.into();
    assert_eq!(h.run(Mode::Button), 0);
    blocked(
        &h,
        "review: the repository allows only rebase merges, and the review never rebases",
    );

    let h = Harness::new();
    h.world().checkout_fails = true;
    assert_eq!(h.run(Mode::Button), 0);
    blocked(
        &h,
        "review: the PR branch feat/x is missing on the remote: check the PR (closed with its \
branch deleted, or the wrong PR linked), re-link it, then move the card to Testing",
    );
    // No checkout, nothing to remove.
    assert_eq!(h.called("worktree remove"), 0);

    let h = Harness::new();
    h.world().checkout_fails = true;
    h.world().checkout_stderr = "fatal: unable to access: Could not resolve host".into();
    assert_eq!(h.run(Mode::Button), 0);
    blocked(
        &h,
        "review: could not check out the PR branch: git fetch failed: fatal: unable to access: \
Could not resolve host",
    );
}

#[test]
fn the_sensitive_file_gate_stops_an_auto_merge_but_not_a_click() {
    let h = Harness::new();
    h.world().files = vec![".github/workflows/ci.yml".into(), "src/lib.rs".into()];
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(
        h.comments(),
        [
            "🔍 review round 1: clean".to_string(),
            "🛡 reviewed and green, but it touches .github/workflows/ci.yml: needs your merge (click Review & merge)".to_string(),
        ]
    );
    assert!(h.moves().is_empty());
    assert_eq!(h.called("gh pr merge https"), 0);

    let h = Harness::new();
    h.world().files = vec!["Cargo.lock".into()];
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.moves()[0].0, "done");
}

#[test]
fn the_gate_counts_files_github_did_not_list() {
    let h = Harness::new();
    h.world().changed = Some(150);
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(
        h.comments()[1],
        "🛡 reviewed and green, but it touches more files than GitHub lists (150 changed): needs your merge (click Review & merge)"
    );
    let h = Harness::new();
    h.world().changed = Some(5);
    h.world().files = vec!["uv.lock".into()];
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(
        h.comments()[1],
        "🛡 reviewed and green, but it touches uv.lock and 4 more files not listed: needs your merge (click Review & merge)"
    );
}

#[test]
fn auto_merge_turned_off_during_the_run_does_not_merge() {
    let h = Harness::new();
    h.script_projects(vec![project(true), project(true), project(false)]);
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(
        h.comments()[1],
        "review: auto-merge was turned off, not merging"
    );
    assert_eq!(h.called("gh pr merge https"), 0);
}

#[test]
fn a_card_that_left_testing_is_not_merged() {
    let h = Harness::new();
    h.script_cards(vec![card("testing"), card("testing"), card("blocked")]);
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.comments()[1], "review: card left Testing, not merging");
    assert_eq!(h.called("gh pr merge https"), 0);
    assert!(h.moves().is_empty());
}

#[test]
fn a_refused_merge_blocks_with_the_text() {
    let h = Harness::new();
    h.world().merge = [crate::ext::cmd::CmdOutput::fail(
        1,
        "Pull request is not mergeable",
    )]
    .into();
    assert_eq!(h.run(Mode::Button), 0);
    blocked(&h, "review: merge refused: Pull request is not mergeable");
}

#[test]
fn a_head_that_keeps_moving_while_merging_blocks_on_the_second_time() {
    let h = Harness::new();
    h.world().merge = [crate::ext::cmd::CmdOutput::fail(
        1,
        "GraphQL: Head branch was modified. Review and try the merge again.",
    )]
    .into();
    assert_eq!(h.run(Mode::Button), 0);
    blocked(&h, "review: PR head kept moving while merging, not merging");
    assert_eq!(h.called("gh pr merge https"), 2);
    assert_eq!(h.called("checkout --detach"), 1);
}

#[test]
fn a_pr_head_that_moved_after_the_review_is_reviewed_again() {
    let h = Harness::new();
    h.world().review_moves_head = Some("sha9ccccccc".into());
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(
        h.comments(),
        ["🔍 review round 1: clean", "🔍 review round 2: clean"]
    );
    assert!(h.calls().contains(&format!(
        "gh pr merge {URL} --merge --match-head-commit sha9ccccccc"
    )));
}

#[test]
fn ci_pending_past_thirty_minutes_ends_with_exit_75() {
    let h = Harness::new();
    h.world().checks = [PENDING.to_string()].into();
    assert_eq!(h.run(Mode::Button), 75);
    assert_eq!(
        h.comments(),
        ["review: CI still pending after 30 min, click Review & merge to retry"]
    );
    assert!(h.moves().is_empty());
    assert_eq!(h.clock.sleeps.get(), 60);
}

#[test]
fn a_run_past_two_hours_blocks() {
    let h = Harness::new();
    h.clock.step.set(3000.0);
    assert_eq!(h.run(Mode::Button), 0);
    blocked(&h, "review: run exceeded 2 h");
}

#[test]
fn an_unexpected_error_comments_and_exits_1() {
    let h = Harness::new();
    h.world().pr_view_fails = true;
    assert_eq!(h.run(Mode::Button), 1);
    assert_eq!(
        h.comments(),
        ["review: runner crashed: gh pr view failed: GraphQL: Could not resolve to a PullRequest"]
    );
    assert!(h.moves().is_empty());
}

#[test]
fn the_runner_log_lands_in_the_run_dir() {
    let h = Harness::new();
    h.world().state = "CLOSED".into();
    h.run(Mode::Button);
    let log = std::fs::read_to_string(h.run_dir().join("runner.log")).unwrap();
    assert!(log.contains("closed without merging"));
}
