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

/// A queued macOS job, and another job running on `labels` in run 901.
fn beside_running(h: &Harness, labels: &str) {
    let mut job = queued();
    job["labels"] = json!(["macos-latest"]);
    h.world().jobs.insert(501, job);
    let other = json!({"id": 601, "run_id": 901, "status": "in_progress", "labels": [labels]});
    h.world().run_jobs.insert(901, vec![other]);
}

#[test]
fn a_job_waiting_behind_other_jobs_of_its_runner_os_is_not_cancelled() {
    // T-566: a job only waiting on the account's macOS concurrency limit is no outage.
    let h = Harness::new();
    h.world().checks = [memory("pending")].into();
    beside_running(&h, "macos-14");
    assert_eq!(h.run(Mode::Button), 75, "the 30-min wait still applies");
    assert_eq!(h.called(CANCEL), 0);
    assert!(h.called("gh api repos/bot/r/actions/runs?status=in_progress") >= 1);
    assert_eq!(
        h.comments(),
        ["review: CI still pending after 30 min, click Review & merge to retry"]
    );
}

#[test]
fn a_job_running_on_another_runner_os_does_not_hold_the_cancel() {
    let h = Harness::new();
    h.world().checks = [memory("pending")].into();
    beside_running(&h, "ubuntu-latest");
    assert_eq!(h.run(Mode::Button), 0, "the outage block");
    assert_eq!(h.called(CANCEL), 2);
    assert_eq!(h.moves()[0].0, "blocked");
}

#[test]
fn unreadable_running_jobs_hold_the_cancel_until_the_next_poll() {
    let h = Harness::new();
    h.world().checks = [memory("pending")].into();
    h.world().jobs.insert(501, queued());
    h.world().runs_blips = 1;
    assert_eq!(h.run(Mode::Button), 0, "the outage block");
    assert_eq!(h.called(CANCEL), 2);
    assert_eq!(
        h.called("gh api repos/bot/r/actions/runs?status=in_progress"),
        4,
        "the failed read, then one before each cancel and one before the block"
    );
}

#[test]
fn a_refused_rerun_of_its_own_cancel_is_retried_without_a_budget_charge() {
    // T-566: `gh run rerun` refused while the cancelled run is still finishing.
    let h = Harness::new();
    let mut checks = vec![memory("pending"); polls_to_threshold() + 2];
    checks.extend([memory("cancel"), memory("cancel"), PASS.to_string()]);
    h.world().checks = checks.into();
    h.world().jobs.insert(501, queued());
    h.world().rerun_refusals = 1;
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.called(CANCEL), 1);
    assert_eq!(h.called(RERUN), 2, "refused once, then re-run");
    let comments = h.comments();
    assert!(comments.contains(&cancel_comment(1)), "{comments:?}");
    assert!(
        !comments
            .iter()
            .any(|c| c.contains("(2 of 2)") || c.contains("(no steps ran)")),
        "no second count: {comments:?}"
    );
    assert_eq!(fix_rounds(&h), 0);
    assert_eq!(h.moves()[0].0, "done");
}

const LINK2: &str = "https://github.com/bot/r/actions/runs/901/job/701";

/// Two stuck checks: `memory` (run 900) and `memory2` (run 901), both in `bucket`.
fn two_runs(bucket: &str) -> String {
    let state = match bucket {
        "pending" => "QUEUED",
        "cancel" => "CANCELLED",
        _ => "FAILURE",
    };
    json!([
        {"name": "rust", "state": "SUCCESS", "bucket": "pass", "link": ""},
        {"name": "memory", "state": state, "bucket": bucket, "link": LINK},
        {"name": "memory2", "state": state, "bucket": bucket, "link": LINK2},
    ])
    .to_string()
}

#[test]
fn a_failed_read_of_the_running_jobs_keeps_the_queued_since() {
    // T-566 edge: one failed `in_progress` read is retried at the next poll, not 600 s later.
    let h = Harness::new();
    let mut checks = vec![memory("pending"); polls_to_threshold()];
    checks.extend([memory("pending"), memory("cancel"), PASS.to_string()]);
    h.world().checks = checks.into();
    h.world().jobs.insert(501, queued());
    h.world().runs_blips = 1;
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(
        h.called(CANCEL),
        1,
        "cancelled at the next poll, not 10 min later"
    );
    assert_eq!(h.called(RERUN), 1);
    assert!(
        h.comments().contains(&cancel_comment(1)),
        "{:?}",
        h.comments()
    );
    assert!(!h.comments().iter().any(|c| c.contains("no steps ran")));
    assert_eq!(h.moves()[0].0, "done");
}

#[test]
fn a_partly_refused_rerun_gives_the_accepted_run_the_grace_and_no_second_charge() {
    // T-566 edge: run 900's re-run is refused, run 901's accepted. Its checks still show
    // the cancel for two polls (grace), then CI leaves failure: the refused run is no longer
    // its own cancel, so a later failure of it is a fresh runner outage.
    let h = Harness::new();
    let mut queued_two = queued();
    queued_two["id"] = json!(701);
    queued_two["run_id"] = json!(901);
    let mut checks = vec![two_runs("pending"); polls_to_threshold()];
    checks.extend([two_runs("cancel"), two_runs("cancel")]);
    checks.extend(vec![two_runs("pending"); 6]);
    checks.extend([two_runs("cancel"), PASS.to_string()]);
    h.world().checks = checks.into();
    h.world().jobs.insert(501, queued());
    h.world().jobs.insert(701, queued_two);
    h.world().rerun_refusals = 1;
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.called("gh run cancel"), 2);
    let outage: Vec<String> = h
        .comments()
        .into_iter()
        .filter(|c| c.contains("GitHub runner"))
        .collect();
    assert_eq!(
        outage,
        [
            "review: memory, memory2 waited over 10 min in the queue with no GitHub runner, \
cancelling and re-running them (1 of 2)",
            "review: memory, memory2 never got a GitHub runner (no steps ran), re-running them \
(2 of 2)",
        ]
    );
    assert_eq!(h.moves()[0].0, "done");
}

#[test]
fn a_run_still_refused_30_min_after_the_cancel_stops_though_another_was_accepted() {
    // T-613: both re-runs refused for 25 min, then run 901's is accepted. Run 900 may stay
    // refused 30 min after the cancel, not 30 min after 901's re-run.
    let h = Harness::new();
    let mut queued_two = queued();
    queued_two["id"] = json!(701);
    queued_two["run_id"] = json!(901);
    let refused = (25.0 * 60.0 / POLL_SEC) as usize;
    let mut checks = vec![two_runs("pending"); polls_to_threshold()];
    checks.extend(vec![two_runs("cancel"); refused + 1]);
    let one_left = json!([
        {"name": "memory", "state": "CANCELLED", "bucket": "cancel", "link": LINK},
        {"name": "memory2", "state": "QUEUED", "bucket": "pending", "link": LINK2},
    ]);
    checks.push(one_left.to_string());
    h.world().checks = checks.into();
    h.world().jobs.insert(501, queued());
    h.world().jobs.insert(701, queued_two);
    h.world().run_refusals = [(900, u32::MAX), (901, refused as u32)].into();
    assert_eq!(h.run(Mode::Button), 75);
    assert_eq!(h.called("gh run rerun 901"), refused + 1);
    let tries = h.called(RERUN);
    assert!((56..=60).contains(&tries), "about 30 min of polls: {tries}");
    assert!(h.comments().iter().any(|c| c.contains("refused to re-run")));
}

#[test]
fn a_list_of_running_jobs_that_keeps_failing_is_read_less_and_less_often() {
    // T-613: a token without actions:read fails every read; back off from 30 s to 600 s.
    let h = Harness::new();
    h.world().checks = [memory("pending")].into();
    h.world().jobs.insert(501, queued());
    h.world().runs_blips = u32::MAX;
    assert_eq!(h.run(Mode::Button), 75, "the 30-min wait still applies");
    assert_eq!(h.called(CANCEL), 0);
    let reads = h.called("gh api repos/bot/r/actions/jobs/501");
    assert_eq!(reads, 6, "after 600 s: +30, +60, +120, +240, +480 s");
    let list = h.called("gh api repos/bot/r/actions/runs?status=in_progress");
    assert_eq!(list, 3 * reads, "gh tries a 502 three times per read");
}
