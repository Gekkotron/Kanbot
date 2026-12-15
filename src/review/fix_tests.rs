//! Fix rounds, CI waits, claude failures and conflicts of the review runner.

use serde_json::json;

use crate::ext::cmd::CmdOutput;
use crate::review::Mode;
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

const BOOM: &str = "[important] a.rs:3 — boom";
const CODE_LIMIT: &str =
    "review: still not clean after 2 code-fix rounds (CI and review findings):";
const MERGE_LIMIT: &str =
    "review: still not clean after 3 merge rounds (conflicts with the base branch):";

#[test]
fn an_important_finding_gets_a_fix_round_then_a_second_review() {
    let h = Harness::new();
    h.world().reviews = [important(), CLEAN.to_string()].into();
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(
        h.comments(),
        [
            format!("🔍 review round 1:\n{BOOM}"),
            "🔧 fix round 1:\nfix: the thing".to_string(),
            "🔍 review round 2: clean".to_string(),
        ]
    );
    let fix = claude_args(&h, 1);
    assert!(fix[1].starts_with(&format!(
        "Fix these blocking review findings on this PR:\n{BOOM}\n\nFix only these."
    )));
    assert!(!fix.contains(&"--json-schema".to_string()));
    let calls = h.calls();
    assert!(
        calls
            .iter()
            .any(|c| c.ends_with("push --no-verify origin HEAD:feat/x"))
    );
    assert!(calls.contains(&format!(
        "gh pr merge {URL} --merge --match-head-commit sha2bbbbbbb"
    )));
    assert_eq!(h.moves()[0].1, "✅ merged #7 at sha2bbb");
}

#[test]
fn nits_never_block() {
    let h = Harness::new();
    h.world().reviews = [nit_only()].into();
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(
        h.comments(),
        [
            "🔍 review round 1:\n[nit] a.rs — style",
            "📝 1 open finding of PR #7 filed as T-002"
        ]
    );
    assert_eq!(h.moves()[0].0, "done");
    assert_eq!(h.called("push --no-verify origin"), 0);
}

#[test]
fn two_fix_rounds_are_the_limit() {
    let h = Harness::new();
    h.world().reviews = [important()].into();
    assert_eq!(h.run(Mode::Button), 0);
    blocked(&h, &format!("{CODE_LIMIT}\n{BOOM}"));
    assert_eq!(h.called("push --no-verify origin"), 2);
}

#[test]
fn a_fix_round_that_commits_nothing_or_fails_blocks() {
    let h = Harness::new();
    h.world().reviews = [important()].into();
    h.world().fix_commits = false;
    assert_eq!(h.run(Mode::Button), 0);
    blocked(&h, "review: fix round 1 produced no commit: fixed");

    let h = Harness::new();
    h.world().reviews = [important()].into();
    h.world().fix_out = [CmdOutput::ok(r#"{"is_error":true,"result":"it broke"}"#)].into();
    assert_eq!(h.run(Mode::Button), 0);
    blocked(&h, "review: fix round 1 failed: it broke");
    assert_eq!(h.called("push --no-verify origin"), 0);
}

#[test]
fn a_fix_round_with_no_commit_says_why_with_the_end_of_the_result() {
    let h = Harness::new();
    h.world().reviews = [important()].into();
    h.world().fix_commits = false;
    let why = format!(
        "{}Nothing to fix: rerun with gh run rerun 42 --failed",
        "x".repeat(400)
    );
    h.world().fix_out = [CmdOutput::ok(json!({ "result": why }).to_string())].into();
    assert_eq!(h.run(Mode::Button), 0);
    let reason = &h.moves()[0].1;
    assert!(reason.starts_with("review: fix round 1 produced no commit: …x"));
    assert!(reason.ends_with("rerun with gh run rerun 42 --failed"));
    let tail = reason.split_once("commit: …").unwrap().1;
    assert_eq!(tail.chars().count(), 300);

    // An empty result keeps the bare line.
    let h = Harness::new();
    h.world().reviews = [important()].into();
    h.world().fix_commits = false;
    h.world().fix_out = [CmdOutput::ok(r#"{"result":"  "}"#)].into();
    assert_eq!(h.run(Mode::Button), 0);
    blocked(&h, "review: fix round 1 produced no commit");
}

#[test]
fn a_fix_round_stops_when_the_card_left_testing() {
    let h = Harness::new();
    h.world().reviews = [important()].into();
    // start, loop top, then the check after the fix commit.
    h.script_cards(vec![card("testing"), card("testing"), card("done")]);
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.comments()[1], "review: card left Testing, stopping");
    assert_eq!(h.called("push --no-verify origin"), 0);
}

#[test]
fn a_failed_push_blocks_with_its_tail() {
    let h = Harness::new();
    h.world().reviews = [important()].into();
    let long = format!("{}\nremote: pre-push hook failed: test_x", "x".repeat(2000));
    h.world().push = [CmdOutput::fail(1, long)].into();
    assert_eq!(h.run(Mode::Button), 0);
    let reason = &h.moves()[0].1;
    assert!(reason.starts_with("review: push failed: …"));
    assert!(reason.ends_with("pre-push hook failed: test_x"));
    assert_eq!(
        reason.chars().count(),
        "review: push failed: ".chars().count() + 1501
    );
}

/// What a vitest pre-push hook prints with colour on: the failing test, then a coloured
/// code frame and box rules that alone are longer than the quoted tail.
fn coloured_hook_output(failing: &str) -> String {
    let rule = "⎯".repeat(40);
    let mut out = format!("\u{1b}[41m\u{1b}[1m FAIL \u{1b}[22m\u{1b}[49m {failing}\n");
    out.push_str(&format!(
        "\u{1b}[31m{rule} Failed Tests 1 {rule}\u{1b}[39m\n"
    ));
    for n in 30..70 {
        out.push_str(&format!(
            "\u{1b}[33m,\u{1b}[39m () \u{1b}[33m=>\u{1b}[39m {{  \u{1b}[90m {n}|\u{1b}[39m it(\n"
        ));
    }
    out.push_str("\u{1b}[31m\u{1b}[1merror: failed to push some refs\u{1b}[22m\u{1b}[39m\n");
    out
}

#[test]
fn a_coloured_hook_output_blocks_as_plain_text_with_the_failing_test() {
    let failing = "src/api.test.ts > routes > is not registered (404)";
    let raw = coloured_hook_output(failing);
    // Cut raw, the tail would have lost the failing test to colour codes.
    let raw_tail: String = raw.chars().skip(raw.chars().count() - 1500).collect();
    assert!(!raw_tail.contains(failing));
    let h = Harness::new();
    h.world().reviews = [important()].into();
    h.world().push = [CmdOutput::fail(1, raw)].into();
    assert_eq!(h.run(Mode::Button), 0);
    let reason = &h.moves()[0].1;
    assert!(!reason.contains('\u{1b}'), "{reason}");
    assert!(reason.starts_with(&format!("review: push failed: FAIL  {failing}\n")));
    assert!(reason.contains("⎯⎯⎯ Failed Tests 1 ⎯⎯⎯\n, () => {   30| it("));
    assert!(reason.ends_with("error: failed to push some refs"));
}

#[test]
fn the_push_runs_with_colour_off() {
    let h = Harness::new();
    h.world().reviews = [important(), CLEAN.to_string()].into();
    h.run(Mode::Button);
    let specs = h.fake.specs();
    let push = specs
        .iter()
        .find(|s| s.args.iter().any(|a| a == "push"))
        .expect("a push");
    for (k, v) in crate::ext::plain::NO_COLOR_ENV {
        assert!(push.env.iter().any(|(a, b)| a == k && b == v), "{k}={v}");
    }
}

#[test]
fn a_rejected_push_is_rechecked_once_then_blocks() {
    let race = CmdOutput::fail(
        1,
        " ! [rejected]        HEAD -> feat/x (fetch first)\nerror: failed to push",
    );
    let h = Harness::new();
    h.world().reviews = [important(), CLEAN.to_string()].into();
    h.world().push = [race.clone()].into();
    assert_eq!(h.run(Mode::Button), 0);
    assert!(
        h.comments()
            .contains(&"review: push rejected (someone pushed meanwhile); re-checking".to_string())
    );
    assert_eq!(h.moves()[0].0, "done");

    let h = Harness::new();
    h.world().reviews = [important()].into();
    h.world().push = [race].into();
    assert_eq!(h.run(Mode::Button), 0);
    assert!(
        h.moves()[0]
            .1
            .starts_with("review: push rejected twice: ! [rejected]")
    );
}

#[test]
fn a_hook_that_merely_says_rejected_is_not_a_race() {
    let h = Harness::new();
    h.world().reviews = [important()].into();
    h.world().push = [CmdOutput::fail(1, "hook: change rejected by policy")].into();
    assert_eq!(h.run(Mode::Button), 0);
    assert!(
        h.moves()[0]
            .1
            .starts_with("review: push failed: hook: change rejected")
    );
}

#[test]
fn a_usage_limit_ends_with_exit_75_in_a_review_or_a_fix() {
    let limit = r#"{"is_error":true,"result":"Claude AI usage limit reached|1700000000"}"#;
    let h = Harness::new();
    h.world().reviews = [limit.to_string()].into();
    assert_eq!(h.run(Mode::Button), 75);
    assert_eq!(
        h.comments(),
        ["review: Claude usage limit reached, click Review & merge to retry"]
    );
    assert!(h.moves().is_empty());

    let h = Harness::new();
    h.world().reviews = [important()].into();
    h.world().fix_out = [CmdOutput::fail(1, "You've hit your session limit")].into();
    assert_eq!(h.run(Mode::Button), 75);
    assert_eq!(
        h.comments()[1],
        "review: Claude usage limit reached, click Review & merge to retry"
    );
}

#[test]
fn claude_problems_block_with_their_own_reasons() {
    let mut h = Harness::new();
    h.claude_bin = None;
    assert_eq!(h.run(Mode::Button), 0);
    blocked(&h, "review: claude CLI not found");

    let h = Harness::new();
    h.world().review_timeout = true;
    assert_eq!(h.run(Mode::Button), 0);
    blocked(&h, "review: claude timed out");

    let h = Harness::new();
    h.world().reviews = [r#"{"is_error":true,"result":"oops"}"#.to_string()].into();
    assert_eq!(h.run(Mode::Button), 0);
    blocked(&h, "review: could not read the review verdict: oops");
}

#[test]
fn a_failing_ci_is_rerun_once_then_fixed() {
    let h = Harness::new();
    h.world().checks = [FAIL, FAIL, FAIL, FAIL, FAIL, PASS]
        .map(String::from)
        .into();
    h.world().runs = json!([
        {"databaseId": 11, "conclusion": "failure", "headSha": "sha1aaaaaaa"},
        {"databaseId": 12, "conclusion": "success", "headSha": "sha1aaaaaaa"},
    ])
    .to_string();
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.called("gh run rerun 11 --failed -R bot/r"), 1);
    assert_eq!(h.called("gh run rerun 12"), 0);
    let brief = &claude_args(&h, 0)[1];
    assert!(
        brief.starts_with(
            "CI is failing on this PR. Fix the failures below.\n\nFailing checks: ci\n"
        )
    );
    assert!(
        h.comments()
            .contains(&"🔧 fix round 1:\nfix: the thing".to_string())
    );
    assert_eq!(h.moves()[0].0, "done");
}

#[test]
fn ci_still_failing_after_two_fix_rounds_blocks() {
    let h = Harness::new();
    h.world().checks = [FAIL.to_string()].into();
    assert_eq!(h.run(Mode::Button), 0);
    assert!(
        h.moves()[0]
            .1
            .starts_with(&format!("{CODE_LIMIT}\nFailing checks: ci"))
    );
}

#[test]
fn a_conflicting_pr_gets_a_fix_round_with_the_merge_brief() {
    let h = Harness::new();
    h.world().mergeable = ["MERGEABLE", "CONFLICTING", "MERGEABLE"]
        .map(String::from)
        .into();
    assert_eq!(h.run(Mode::Button), 0);
    let brief = &claude_args(&h, 0)[1];
    assert!(brief.starts_with(
        "This PR conflicts with main. Resolve the merge conflicts: merge origin/main into this \
checkout (git fetch origin main; a merge commit, never a rebase) and resolve them.\n\nFix only these."
    ));
    assert_eq!(h.moves()[0].0, "done");
}

#[test]
fn merging_the_base_branch_does_not_use_up_the_code_fix_rounds() {
    let h = Harness::new();
    // start, then two conflicts in a row (other PRs merged meanwhile), then mergeable.
    h.world().mergeable = ["MERGEABLE", "CONFLICTING", "CONFLICTING", "MERGEABLE"]
        .map(String::from)
        .into();
    h.world().reviews = [important(), CLEAN.to_string()].into();
    assert_eq!(h.run(Mode::Button), 0);
    assert!(claude_args(&h, 0)[1].starts_with("This PR conflicts with main."));
    assert!(claude_args(&h, 1)[1].starts_with("This PR conflicts with main."));
    assert!(claude_args(&h, 3)[1].starts_with(&format!(
        "Fix these blocking review findings on this PR:\n{BOOM}"
    )));
    assert!(
        h.comments()
            .contains(&"🔧 fix round 3:\nfix: the thing".to_string())
    );
    assert_eq!(h.called("push --no-verify origin"), 3);
    assert_eq!(h.moves()[0].0, "done");
}

#[test]
fn merge_rounds_have_their_own_limit() {
    let h = Harness::new();
    h.world().mergeable = ["MERGEABLE", "CONFLICTING"].map(String::from).into();
    assert_eq!(h.run(Mode::Button), 0);
    blocked(&h, &format!("{MERGE_LIMIT}\nmerge conflicts with main"));
    assert_eq!(h.called("push --no-verify origin"), 3);
}

#[test]
fn stale_mergeability_is_polled_then_the_checkout_is_resynced() {
    let h = Harness::new();
    h.world().mergeable = ["CONFLICTING".to_string()].into();
    h.world().push_remote("sha9ccccccc");
    assert_eq!(h.run(Mode::Button), 0);
    assert!(h.clock.sleeps.get() >= 6);
    assert!(h.called("checkout --detach origin/feat/x") >= 1);
    assert!(
        h.moves()[0]
            .1
            .starts_with(&format!("{MERGE_LIMIT}\nmerge conflicts with main"))
    );
}

#[test]
fn dependencies_are_installed_before_each_fix_and_before_the_push() {
    let h = Harness::new();
    // The checkout is the run dir's `wt`: give it a lockfile.
    std::fs::create_dir_all(h.run_dir().join("wt")).unwrap();
    std::fs::write(h.run_dir().join("wt/package.json"), "{}").unwrap();
    std::fs::write(h.run_dir().join("wt/package-lock.json"), "{}").unwrap();
    h.fake.on("npm ci", CmdOutput::fail(1, "npm ERR! boom"));
    h.world().reviews = [important(), CLEAN.to_string()].into();
    assert_eq!(h.run(Mode::Button), 0);
    // One install: an unchanged lockfile is not retried, a failure is only noted.
    assert_eq!(h.called("npm ci"), 1);
    assert!(h.comments().contains(&"review: could not install dependencies, the push may fail: npm ci (exit 1): npm ERR! boom".to_string()));
}
