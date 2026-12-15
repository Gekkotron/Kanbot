//! Review only and Fix now (docs/BEHAVIOR.md, A.2.10), with a fake board, gh, git and claude.

use serde_json::json;

use crate::review::Mode;
use crate::review::testutil::*;

const BOOM: &str = "[important] a.rs:3 — boom";

fn claude_calls(h: &Harness) -> Vec<Vec<String>> {
    h.fake
        .specs()
        .iter()
        .filter(|s| s.program == "/fake/claude")
        .map(|s| {
            s.args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        })
        .collect()
}

fn assert_checkout_removed(h: &Harness) {
    let calls = h.calls();
    let n = calls.len();
    assert!(calls[n - 2].starts_with("git -C /repo worktree remove --force "));
    assert_eq!(calls[n - 1], "git -C /repo worktree prune");
}

#[test]
fn review_only_posts_the_findings_and_neither_fixes_nor_merges() {
    let h = Harness::new();
    h.world().reviews = [important()].into();
    assert_eq!(h.run(Mode::ReviewOnly), 0);
    assert_eq!(h.comments(), [format!("🔍 review round 1:\n{BOOM}")]);
    assert!(h.moves().is_empty(), "the card stays in Testing");
    assert_eq!(claude_calls(&h).len(), 1, "one review, no fix");
    assert_eq!(h.called("gh pr merge https"), 0);
    assert_eq!(h.called("push --no-verify origin"), 0);
    assert_eq!(h.called("gh pr checks"), 0, "no CI wait");
    assert_eq!(h.called("gh api repos/"), 0, "no merge method needed");
    assert_checkout_removed(&h);
}

#[test]
fn review_only_works_on_a_card_that_is_not_in_testing() {
    for status in ["in_progress", "blocked", "uat"] {
        let h = Harness::new();
        h.set_card(card(status));
        assert_eq!(h.run(Mode::ReviewOnly), 0, "{status}");
        assert_eq!(h.comments(), ["🔍 review round 1: clean"], "{status}");
        assert!(h.moves().is_empty());
    }
}

#[test]
fn review_only_never_moves_the_card_to_blocked() {
    let h = Harness::new();
    h.world().reviews = [r#"{"is_error":true,"result":"no"}"#.to_string()].into();
    assert_eq!(h.run(Mode::ReviewOnly), 0);
    assert_eq!(
        h.comments(),
        ["review: could not read the review verdict: no"]
    );
    assert!(h.moves().is_empty());
}

#[test]
fn review_only_of_an_archived_card_does_nothing() {
    let h = Harness::new();
    let mut c = card("testing");
    c["archived_at"] = json!("2026-12-01T00:00:00");
    h.set_card(c);
    assert_eq!(h.run(Mode::ReviewOnly), 0);
    assert_eq!(h.comments(), ["review: card is archived, nothing to do"]);
    assert!(claude_calls(&h).is_empty());
}

#[test]
fn review_only_works_on_a_repo_that_allows_only_rebase() {
    let h = Harness::new();
    h.world().methods = r#"{"allow_merge_commit":false,"allow_squash_merge":false}"#.into();
    assert_eq!(h.run(Mode::ReviewOnly), 0);
    assert_eq!(h.comments(), ["🔍 review round 1: clean"]);
}

#[test]
fn fix_runs_one_round_on_the_brief_pushes_and_does_not_merge() {
    let h = Harness::new();
    assert_eq!(h.run_with_brief(Mode::Fix, Some("Rename foo to bar")), 0);
    assert_eq!(h.comments(), ["🔧 fix round 1:\nfix: the thing"]);
    assert!(h.moves().is_empty(), "the card stays where it is");
    let calls = claude_calls(&h);
    assert_eq!(calls.len(), 1, "one fix, no review");
    assert!(calls[0][1].starts_with("Rename foo to bar\n\nFix only these."));
    assert!(!calls[0].contains(&"--json-schema".to_string()));
    assert_eq!(h.called("push --no-verify origin HEAD:feat/x"), 1);
    assert_eq!(h.called("gh pr merge https"), 0);
    assert_checkout_removed(&h);
}

#[test]
fn fix_works_on_a_blocked_card() {
    let h = Harness::new();
    h.set_card(card("blocked"));
    assert_eq!(h.run_with_brief(Mode::Fix, Some("Do it")), 0);
    assert_eq!(h.comments(), ["🔧 fix round 1:\nfix: the thing"]);
    assert!(h.moves().is_empty());
}

#[test]
fn a_fix_with_no_commit_is_a_comment_not_a_block() {
    let h = Harness::new();
    h.world().fix_commits = false;
    assert_eq!(h.run_with_brief(Mode::Fix, Some("Do it")), 0);
    assert_eq!(
        h.comments(),
        ["review: fix round 1 produced no commit: fixed"]
    );
    assert!(h.moves().is_empty());
    assert_eq!(h.called("push --no-verify origin"), 0);
}

#[test]
fn a_fix_without_a_brief_runs_nothing() {
    for brief in [None, Some("  \n")] {
        let h = Harness::new();
        assert_eq!(h.run_with_brief(Mode::Fix, brief), 0);
        assert_eq!(h.comments(), ["review: no fix brief, nothing to do"]);
        assert!(claude_calls(&h).is_empty());
        assert_eq!(h.called("worktree add"), 0);
    }
}

#[test]
fn a_fix_stops_before_the_push_when_the_card_was_archived_meanwhile() {
    let h = Harness::new();
    let mut gone = card("in_progress");
    gone["archived_at"] = json!("2026-12-01T00:00:00");
    h.script_cards(vec![card("in_progress"), gone]);
    assert_eq!(h.run_with_brief(Mode::Fix, Some("Do it")), 0);
    assert_eq!(h.comments(), ["review: card was archived, stopping"]);
    assert_eq!(h.called("push --no-verify origin"), 0);
}
