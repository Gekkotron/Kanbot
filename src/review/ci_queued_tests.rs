//! CI jobs queued with no runner: cancelled and re-run on the runner budget, never waited on
//! for the full 30 min (docs/BEHAVIOR.md, A.2.3, T-557).

use serde_json::{Value, json};

use super::QUEUED_NO_RUNNER_SEC;
use crate::review::Mode;
use crate::review::flow::POLL_SEC;
use crate::review::testutil::*;

const LINK: &str = "https://github.com/bot/r/actions/runs/900/job/501";
const OTHER: &str = "https://github.com/bot/r/actions/runs/900/job/502";
const CANCEL: &str = "gh run cancel 900 -R bot/r";
const RERUN: &str = "gh run rerun 900 --failed -R bot/r";

/// One `gh pr checks` answer: `rust` passed, `memory` (job 501 of run 900) in `bucket`.
fn memory(bucket: &str) -> String {
    let state = match bucket {
        "pending" => "QUEUED",
        "cancel" => "CANCELLED",
        _ => "FAILURE",
    };
    json!([
        {"name": "rust", "state": "SUCCESS", "bucket": "pass", "link": ""},
        {"name": "memory", "state": state, "bucket": bucket, "link": LINK},
    ])
    .to_string()
}

fn queued() -> Value {
    json!({"id": 501, "run_id": 900, "status": "queued", "runner_name": null, "steps": []})
}

fn running(id: i64) -> Value {
    json!({"id": id, "run_id": 900, "status": "in_progress", "runner_name": "GitHub Actions 3",
        "steps": [{"name": "Set up job", "status": "completed"}]})
}

/// Polls until a check pending from the first poll is over the threshold.
fn polls_to_threshold() -> usize {
    (QUEUED_NO_RUNNER_SEC / POLL_SEC) as usize + 1
}

fn fix_rounds(h: &Harness) -> usize {
    h.fake
        .specs()
        .iter()
        .filter(|s| s.program == "/fake/claude")
        .filter(|s| !s.args.iter().any(|a| a == "--json-schema"))
        .count()
}

fn cancel_comment(n: u32) -> String {
    format!(
        "review: memory waited over 10 min in the queue with no GitHub runner, cancelling and \
re-running it ({n} of 2)"
    )
}

#[test]
fn a_job_queued_with_no_runner_is_cancelled_then_rerun_on_the_runner_budget() {
    let h = Harness::new();
    let mut checks = vec![memory("pending"); polls_to_threshold() + 2];
    checks.push(memory("cancel"));
    checks.push(PASS.to_string());
    h.world().checks = checks.into();
    h.world().jobs.insert(501, queued());
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.called(CANCEL), 1);
    assert_eq!(h.called(RERUN), 1, "the job GitHub cancelled is re-run");
    assert_eq!(h.called("gh run list"), 0, "not the code-failure rerun");
    let comments = h.comments();
    assert!(comments.contains(&cancel_comment(1)), "{comments:?}");
    assert!(
        !comments.iter().any(|c| c.contains("(no steps ran)")),
        "the re-run of its own cancel is not counted again: {comments:?}"
    );
    assert!(!comments.iter().any(|c| c.contains("still pending")));
    assert_eq!(fix_rounds(&h), 0);
    assert_eq!(h.moves()[0].0, "done");
}

#[test]
fn a_job_never_getting_a_runner_blocks_on_the_outage_once_the_budget_is_spent() {
    let h = Harness::new();
    h.world().checks = [memory("pending")].into();
    h.world().jobs.insert(501, queued());
    assert_eq!(h.run(Mode::Button), 0, "a block, not exit 75");
    assert_eq!(h.called(CANCEL), 2);
    let comments = h.comments();
    assert!(comments.contains(&cancel_comment(1)));
    assert!(comments.contains(&cancel_comment(2)));
    assert!(!comments.iter().any(|c| c.contains("still pending")));
    assert_eq!(
        h.moves(),
        [(
            "blocked".to_string(),
            "review: CI never got a GitHub runner (runner outage) after 2 re-runs: memory"
                .to_string(),
            "testing".to_string()
        )]
    );
}

#[test]
fn a_job_github_cancelled_with_no_steps_is_rerun_not_fixed() {
    // T-551: GitHub cancelled the queued job after 31 min; `gh pr checks` lists it as `fail`.
    let h = Harness::new();
    h.world().checks = [memory("fail"), PENDING.to_string(), PASS.to_string()].into();
    h.world().jobs.insert(
        501,
        json!({"id": 501, "run_id": 900, "status": "completed", "conclusion": "cancelled",
            "runner_name": null, "steps": []}),
    );
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.called(RERUN), 1);
    assert_eq!(h.called(CANCEL), 0);
    assert!(
        h.comments()
            .iter()
            .any(|c| c.contains("memory never got a GitHub runner"))
    );
    assert_eq!(fix_rounds(&h), 0);
    assert_eq!(h.moves()[0].0, "done");
}

#[test]
fn a_running_job_is_waited_on_for_the_full_thirty_minutes() {
    let h = Harness::new();
    h.world().checks = [memory("pending")].into();
    h.world().jobs.insert(501, running(501));
    assert_eq!(h.run(Mode::Button), 75);
    assert_eq!(h.called(CANCEL), 0);
    assert_eq!(
        h.called("gh api repos/bot/r/actions/jobs/501"),
        1,
        "a job seen running is not read again"
    );
    assert_eq!(
        h.comments(),
        ["review: CI still pending after 30 min, click Review & merge to retry"]
    );
}

#[test]
fn a_queued_job_beside_a_running_one_is_still_waited_on() {
    let h = Harness::new();
    let checks = json!([
        {"name": "memory", "state": "QUEUED", "bucket": "pending", "link": LINK},
        {"name": "rust", "state": "IN_PROGRESS", "bucket": "pending", "link": OTHER},
    ])
    .to_string();
    h.world().checks = [checks].into();
    h.world().jobs.insert(501, queued());
    h.world().jobs.insert(502, running(502));
    assert_eq!(h.run(Mode::Button), 75);
    assert_eq!(h.called(CANCEL), 0);
}

#[test]
fn a_pending_check_of_another_ci_is_never_cancelled() {
    let h = Harness::new();
    let checks = json!([
        {"name": "memory", "state": "QUEUED", "bucket": "pending", "link": LINK},
        {"name": "ext", "state": "PENDING", "bucket": "pending", "link": "https://ci.example.com/b/3"},
    ])
    .to_string();
    h.world().checks = [checks].into();
    h.world().jobs.insert(501, queued());
    assert_eq!(h.run(Mode::Button), 75);
    assert_eq!(h.called(CANCEL), 0);
}
