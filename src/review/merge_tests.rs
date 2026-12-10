//! A PR that gets a conflict between its review and its merge (T-450): it goes back through
//! the conflict step instead of blocking.

use crate::ext::cmd::CmdOutput;
use crate::review::Mode;
use crate::review::testutil::*;

/// What GitHub says when the base moved and the PR no longer merges cleanly.
const CANNOT_MERGE: &str = "Pull request bot/r#7 is not mergeable: the merge commit cannot be \
cleanly created.";
const DETOUR: &str = "review: PR #7 conflicts with main since the review (another PR merged first); merging main again";

fn claude_args(h: &Harness, n: usize) -> Vec<String> {
    h.fake
        .specs()
        .iter()
        .filter(|s| s.program == "/fake/claude")
        .nth(n)
        .expect("a claude call")
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

fn merged_at_the_fix(h: &Harness) {
    assert_eq!(
        h.moves(),
        [(
            "done".to_string(),
            "✅ merged #7 at sha2bbb".to_string(),
            "testing".to_string()
        )]
    );
}

#[test]
fn a_pr_conflicting_at_merge_time_merges_the_base_then_is_merged() {
    let h = Harness::new();
    // start (twice), loop, then the merge step's fresh PR conflicts; stale after that.
    h.world().mergeable = [
        "MERGEABLE",
        "MERGEABLE",
        "MERGEABLE",
        "CONFLICTING",
        "MERGEABLE",
    ]
    .map(String::from)
    .into();
    assert_eq!(h.run(Mode::Button), 0);
    assert!(claude_args(&h, 1)[1].starts_with("This PR conflicts with main."));
    assert_eq!(
        h.comments(),
        [
            "🔍 review round 1: clean",
            DETOUR,
            "🔧 fix round 1:\nfix: the thing",
            "🔍 review round 2: clean",
        ]
    );
    assert_eq!(h.called("gh pr merge https"), 1);
    merged_at_the_fix(&h);
}

#[test]
fn a_merge_refused_for_a_conflict_merges_the_base_then_is_merged() {
    let h = Harness::new();
    h.world().merge = [CmdOutput::fail(1, CANNOT_MERGE), CmdOutput::ok("merged")].into();
    assert_eq!(h.run(Mode::Auto), 0);
    assert!(claude_args(&h, 1)[1].starts_with("This PR conflicts with main."));
    assert!(h.comments().contains(&DETOUR.to_string()));
    // CI is waited for again on the new head before the second merge.
    assert!(h.called("gh pr checks") >= 3);
    assert!(h.calls().contains(&format!(
        "gh pr merge {URL} --merge --match-head-commit sha2bbbbbbb"
    )));
    merged_at_the_fix(&h);
}

#[test]
fn a_base_merge_that_left_the_code_as_reviewed_is_not_reviewed_again() {
    let h = Harness::new();
    h.world().diff = Some("diff --git a/a.rs b/a.rs\n+same\n".into());
    h.world().merge = [CmdOutput::fail(1, CANNOT_MERGE), CmdOutput::ok("merged")].into();
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(
        h.comments(),
        [
            "🔍 review round 1: clean",
            DETOUR,
            "🔧 fix round 1:\nfix: the thing",
            "review: merging main left the PR's changes as reviewed, not reviewing again",
        ]
    );
    merged_at_the_fix(&h);
}

#[test]
fn conflicts_at_merge_time_stop_at_the_conflict_budget() {
    let h = Harness::new();
    h.world().merge = [CmdOutput::fail(1, CANNOT_MERGE)].into();
    assert_eq!(h.run(Mode::Button), 0);
    let moves = h.moves();
    assert_eq!(moves.len(), 1);
    assert_eq!(moves[0].0, "blocked");
    assert!(moves[0].1.starts_with("review: still not clean after"));
    assert!(moves[0].1.ends_with("merge conflicts with main"));
}

#[test]
fn other_refusals_still_block_with_the_text() {
    let h = Harness::new();
    let why = "GraphQL: At least 1 approving review is required by reviewers with write access.";
    h.world().merge = [CmdOutput::fail(1, why)].into();
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(
        h.moves(),
        [(
            "blocked".to_string(),
            format!("review: merge refused: {why}"),
            "testing".to_string()
        )]
    );
    assert_eq!(h.called("/fake/claude"), 1);
}

#[test]
fn a_coloured_refusal_blocks_as_plain_text() {
    let h = Harness::new();
    let why = "\u{1b}[31mX\u{1b}[0m Pull request is not mergeable: required checks";
    h.world().merge = [CmdOutput::fail(1, why)].into();
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(
        h.moves()[0].1,
        "review: merge refused: X Pull request is not mergeable: required checks"
    );
}
