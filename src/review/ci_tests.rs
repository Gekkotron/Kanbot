//! CI jobs that never got a runner: re-run, never fixed (docs/BEHAVIOR.md, A.2.3).

use serde_json::{Value, json};

use super::NO_CHECKS_GRACE_SEC;
use crate::review::Mode;
use crate::review::flow::POLL_SEC;
use crate::review::testutil::*;

const LINK: &str = "https://github.com/bot/r/actions/runs/900/job/501";

/// One `gh pr checks` answer: the `memory` job in `bucket`, linked to job 501 of run 900.
fn memory_check(bucket: &str) -> String {
    let state = if bucket == "cancel" {
        "CANCELLED"
    } else {
        "FAILURE"
    };
    json!([
        {"name": "rust", "state": "SUCCESS", "bucket": "pass", "link": ""},
        {"name": "memory", "state": state, "bucket": bucket, "link": LINK},
    ])
    .to_string()
}

fn no_runner() -> Value {
    json!({"id": 501, "run_id": 900, "runner_name": null, "steps": [], "conclusion": "failure"})
}

fn fix_rounds(h: &Harness) -> usize {
    h.fake
        .specs()
        .iter()
        .filter(|s| s.program == "/fake/claude")
        .filter(|s| !s.args.iter().any(|a| a == "--json-schema"))
        .count()
}

fn rerun_comment(n: u32) -> String {
    format!("review: memory never got a GitHub runner (no steps ran), re-running it ({n} of 2)")
}

fn never_ran_is_rerun_not_fixed(bucket: &str) {
    let h = Harness::new();
    h.world().checks = [memory_check(bucket), PENDING.to_string(), PASS.to_string()].into();
    h.world().jobs.insert(501, no_runner());
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.called("gh api repos/bot/r/actions/jobs/501"), 1);
    assert_eq!(h.called("gh run rerun 900 --failed -R bot/r"), 1);
    assert_eq!(h.called("gh run list"), 0, "not the code-failure rerun");
    assert!(h.comments().contains(&rerun_comment(1)));
    assert_eq!(fix_rounds(&h), 0);
    assert_eq!(h.moves()[0].0, "done");
}

#[test]
fn a_failed_job_that_never_got_a_runner_is_rerun_not_fixed() {
    never_ran_is_rerun_not_fixed("fail");
}

#[test]
fn a_cancelled_job_that_never_got_a_runner_is_rerun_not_fixed() {
    never_ran_is_rerun_not_fixed("cancel");
}

#[test]
fn a_job_whose_steps_ran_is_a_real_failure_and_gets_a_fix_round() {
    let h = Harness::new();
    let fail = memory_check("fail");
    h.world().checks = [&fail, &fail, &fail, &fail, &fail, PASS]
        .map(String::from)
        .into();
    h.world().jobs.insert(
        501,
        json!({"id": 501, "runner_name": "GitHub Actions 7", "steps": [{"name": "Set up job"}]}),
    );
    h.world().runs =
        json!([{"databaseId": 900, "conclusion": "failure", "headSha": "sha1aaaaaaa"}]).to_string();
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(
        h.called("gh run list"),
        2,
        "one rerun, then the failed logs"
    );
    assert_eq!(h.called("gh run rerun 900 --failed -R bot/r"), 1);
    assert!(
        !h.comments()
            .iter()
            .any(|c| c.contains("never got a GitHub runner"))
    );
    assert_eq!(fix_rounds(&h), 1);
    assert_eq!(h.moves()[0].0, "done");
}

#[test]
fn a_check_without_an_actions_job_or_a_job_lookup_error_is_a_real_failure() {
    for link in ["https://ci.example.com/build/3", LINK] {
        let h = Harness::new();
        let fail = json!([{"name": "memory", "state": "FAILURE", "bucket": "fail", "link": link}])
            .to_string();
        h.world().checks = [&fail, &fail, &fail, &fail, &fail, PASS]
            .map(String::from)
            .into();
        // No job 501 in the world: the lookup fails, which reads as a real failure.
        assert_eq!(h.run(Mode::Button), 0);
        assert_eq!(fix_rounds(&h), 1, "{link}");
    }
}

#[test]
fn a_job_that_never_gets_a_runner_is_rerun_twice_then_blocks_on_the_outage() {
    let h = Harness::new();
    h.world().checks = [memory_check("fail")].into();
    h.world().jobs.insert(501, no_runner());
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.called("gh run rerun 900 --failed -R bot/r"), 2);
    assert_eq!(fix_rounds(&h), 0);
    let comments = h.comments();
    assert!(comments.contains(&rerun_comment(1)));
    assert!(comments.contains(&rerun_comment(2)));
    assert_eq!(
        h.moves(),
        [(
            "blocked".to_string(),
            "review: CI never got a GitHub runner (runner outage) after 2 re-runs: memory"
                .to_string(),
            "testing".to_string()
        )]
    );
    assert!(!comments.iter().any(|c| c.contains("produced no commit")));
}

#[test]
fn a_never_ran_rerun_restarts_the_thirty_minute_ci_wait() {
    // Queued 25 min, no runner, re-run, then queued 25 min more before it passes: the
    // re-run restarts the CI deadline, so no "still pending after 30 min".
    let h = Harness::new();
    let mut checks: Vec<String> = vec![PENDING.to_string(); 50];
    checks.push(memory_check("cancel"));
    checks.extend(vec![PENDING.to_string(); 50]);
    checks.push(PASS.to_string());
    h.world().checks = checks.into();
    h.world().jobs.insert(501, no_runner());
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.moves()[0].0, "done");
    assert!(!h.comments().iter().any(|c| c.contains("still pending")));
}

/// Start reads MERGEABLE, then the loop finds the PR conflicting.
fn conflicting_at_first(h: &Harness) {
    h.world().mergeable = ["MERGEABLE", "CONFLICTING", "MERGEABLE"]
        .map(String::from)
        .into();
}

fn reviews(h: &Harness) -> usize {
    h.fake
        .specs()
        .iter()
        .filter(|s| s.program == "/fake/claude")
        .filter(|s| s.args.iter().any(|a| a == "--json-schema"))
        .count()
}

#[test]
fn checks_slow_to_register_after_its_own_push_are_waited_for() {
    // A conflicting PR with no checks (GitHub runs none on a conflict): the run merges the
    // base and pushes; the checks of that push show up a minute later.
    let h = Harness::new();
    conflicting_at_first(&h);
    h.world().checks = ["[]", "[]", PENDING, PASS].map(String::from).into();
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(reviews(&h), 1, "reviewed once, after green");
    assert_eq!(h.moves()[0].0, "done");
    assert!(h.called("gh pr checks") >= 4);
}

#[test]
fn no_checks_after_its_own_push_count_as_none_once_the_grace_is_over() {
    let h = Harness::new();
    conflicting_at_first(&h);
    h.world().checks = ["[]".to_string()].into();
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(h.moves()[0].0, "done");
    // The grace after the push: polled until it ran out.
    let polls = (NO_CHECKS_GRACE_SEC / POLL_SEC) as usize;
    assert!(
        h.called("gh pr checks") > polls,
        "{}",
        h.called("gh pr checks")
    );
}
