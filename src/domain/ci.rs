//! CI state of a pull request, derived from two inputs (docs/BEHAVIOR.md, A.0 and A.1.3):
//! the `statusCheckRollup` of `gh pr view` (the sync) and the buckets of `gh pr checks` (the
//! review). Both give `none`, `pending`, `success` or `failure`. A check GitHub left
//! pending although its run has a conclusion is settled from the rollup (T-520).

use chrono::{DateTime, Datelike, Utc};
use serde_json::Value;

const ROLLUP_FAIL: [&str; 4] = ["FAILURE", "ERROR", "CANCELLED", "TIMED_OUT"];
const ROLLUP_OK: [&str; 3] = ["SUCCESS", "SKIPPED", "NEUTRAL"];

/// The value of one `statusCheckRollup` entry: the first non-empty of `conclusion`,
/// `state`, `status`, uppercased.
fn rollup_value(check: &Value) -> String {
    ["conclusion", "state", "status"]
        .iter()
        .filter_map(|k| check.get(k).and_then(Value::as_str))
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .to_uppercase()
}

/// CI state from a `statusCheckRollup` list: empty is `none`; any failing check is
/// `failure`; all passing (or skipped, neutral) is `success`; anything else is `pending`.
pub fn ci_state(checks: &[Value]) -> &'static str {
    if checks.is_empty() {
        return "none";
    }
    let values: Vec<String> = checks.iter().map(rollup_value).collect();
    if values.iter().any(|v| ROLLUP_FAIL.contains(&v.as_str())) {
        "failure"
    } else if values.iter().all(|v| ROLLUP_OK.contains(&v.as_str())) {
        "success"
    } else {
        "pending"
    }
}

/// CI state from the `bucket` of each `gh pr checks` entry: empty is `none`; a `fail` or
/// `cancel` bucket is `failure`; only `pass` and `skipping` is `success`; else `pending`
/// (fail closed).
pub fn ci_state_buckets(checks: &[Value]) -> &'static str {
    if checks.is_empty() {
        return "none";
    }
    let bucket = |c: &Value| {
        c.get("bucket")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let buckets: Vec<String> = checks.iter().map(bucket).collect();
    if buckets.iter().any(|b| b == "fail" || b == "cancel") {
        "failure"
    } else if buckets.iter().all(|b| b == "pass" || b == "skipping") {
        "success"
    } else {
        "pending"
    }
}

/// How long a check GitHub left pending must have had its conclusion before that
/// conclusion counts (T-520).
pub const STALE_CHECK_GRACE_SEC: i64 = 180;

/// The `gh pr checks` bucket of a check-run conclusion; `None` for one it gives no bucket.
fn conclusion_bucket(conclusion: &str) -> Option<&'static str> {
    match conclusion.to_uppercase().as_str() {
        "SUCCESS" => Some("pass"),
        "SKIPPED" | "NEUTRAL" => Some("skipping"),
        "CANCELLED" => Some("cancel"),
        "FAILURE" | "TIMED_OUT" | "ERROR" | "STARTUP_FAILURE" | "ACTION_REQUIRED" => Some("fail"),
        _ => None,
    }
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// The bucket a stale `statusCheckRollup` entry has earned at `now`: it has a conclusion
/// and a real `completedAt` at least [`STALE_CHECK_GRACE_SEC`] ago.
fn stale_bucket(run: &Value, now: DateTime<Utc>) -> Option<&'static str> {
    let bucket = conclusion_bucket(text(run, "conclusion"))?;
    let done = DateTime::parse_from_rfc3339(text(run, "completedAt")).ok()?;
    // GitHub writes 0001-01-01T00:00:00Z for a run that has not completed.
    let real = done.year() >= 2000;
    let old = now.signed_duration_since(done).num_seconds() >= STALE_CHECK_GRACE_SEC;
    (real && old).then_some(bucket)
}

/// Settle the `pending` entries of `gh pr checks` that GitHub left in progress although
/// their check run (the `statusCheckRollup` entry with the same `detailsUrl`, or the same
/// name for a check with no link) already has a conclusion, given long enough ago: each
/// takes that conclusion's bucket. A check still running has no conclusion and stays
/// pending. Returns how many were settled.
pub fn settle_stale(checks: &mut [Value], rollup: &[Value], now: DateTime<Utc>) -> usize {
    let mut settled = 0;
    for check in checks.iter_mut().filter(|c| text(c, "bucket") == "pending") {
        let link = text(check, "link");
        let name = text(check, "name");
        let run = rollup.iter().find(|r| {
            if link.is_empty() {
                text(r, "name") == name
            } else {
                text(r, "detailsUrl") == link
            }
        });
        if let Some(bucket) = run.and_then(|r| stale_bucket(r, now)) {
            check["bucket"] = Value::from(bucket);
            settled += 1;
        }
    }
    settled
}

/// The `gh pr checks` entries in a `fail` or `cancel` bucket.
pub fn failing(checks: &[Value]) -> impl Iterator<Item = &Value> {
    checks.iter().filter(|c| {
        matches!(
            c.get("bucket").and_then(Value::as_str),
            Some("fail" | "cancel")
        )
    })
}

/// The run and job ids of a GitHub Actions job link
/// (`https://github.com/<o>/<r>/actions/runs/<run>/job/<job>`); `None` for any other link.
pub fn actions_job(link: &str) -> Option<(i64, i64)> {
    let path = link.split(['?', '#']).next()?;
    let (_, tail) = path.split_once("/actions/runs/")?;
    let (run, job) = tail.split_once("/job/")?;
    Some((run.parse().ok()?, job.trim_end_matches('/').parse().ok()?))
}

/// A job (`gh api repos/<o>/<r>/actions/jobs/<id>`) that never got a runner: no
/// `runner_name` and no steps. It failed for GitHub, not for the code (A.2.3).
pub fn never_ran(job: &Value) -> bool {
    let runner = job.get("runner_name").and_then(Value::as_str).unwrap_or("");
    let steps = job
        .get("steps")
        .and_then(Value::as_array)
        .is_some_and(|s| !s.is_empty());
    runner.is_empty() && !steps
}

/// A job still `queued` that has no runner and no steps yet: once it has waited long
/// enough, a runner outage (A.2.3, T-557).
pub fn queued_no_runner(job: &Value) -> bool {
    job.get("status").and_then(Value::as_str) == Some("queued") && never_ran(job)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rollup_empty_is_none() {
        assert_eq!(ci_state(&[]), "none");
    }

    #[test]
    fn rollup_failure_wins_over_pending_and_success() {
        let checks = [
            json!({"conclusion": "SUCCESS"}),
            json!({"conclusion": "", "status": "IN_PROGRESS"}),
            json!({"conclusion": "timed_out"}),
        ];
        assert_eq!(ci_state(&checks), "failure");
        for bad in ["FAILURE", "ERROR", "CANCELLED", "TIMED_OUT"] {
            assert_eq!(ci_state(&[json!({"conclusion": bad})]), "failure", "{bad}");
        }
    }

    #[test]
    fn rollup_success_needs_every_check_passing() {
        let ok = [
            json!({"conclusion": "SUCCESS"}),
            json!({"conclusion": "SKIPPED"}),
            json!({"state": "success"}),
            json!({"conclusion": "NEUTRAL"}),
        ];
        assert_eq!(ci_state(&ok), "success");
        let pending = [
            json!({"conclusion": "SUCCESS"}),
            json!({"status": "QUEUED"}),
        ];
        assert_eq!(ci_state(&pending), "pending");
    }

    #[test]
    fn rollup_value_order_is_conclusion_then_state_then_status() {
        // an empty conclusion falls through to the state
        assert_eq!(
            ci_state(&[json!({"conclusion": "", "state": "FAILURE", "status": "COMPLETED"})]),
            "failure"
        );
        assert_eq!(ci_state(&[json!({})]), "pending");
    }

    #[test]
    fn buckets_cover_the_four_states() {
        assert_eq!(ci_state_buckets(&[]), "none");
        assert_eq!(
            ci_state_buckets(&[json!({"bucket": "pass"}), json!({"bucket": "skipping"})]),
            "success"
        );
        assert_eq!(
            ci_state_buckets(&[json!({"bucket": "pass"}), json!({"bucket": "pending"})]),
            "pending"
        );
        assert_eq!(
            ci_state_buckets(&[json!({"bucket": "pending"}), json!({"bucket": "cancel"})]),
            "failure"
        );
        assert_eq!(ci_state_buckets(&[json!({"bucket": "fail"})]), "failure");
        assert_eq!(ci_state_buckets(&[json!({"name": "x"})]), "pending");
    }

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    const BROWSER: &str = "https://github.com/o/r/actions/runs/48507818974/job/9";

    /// PR #64: the `browser` check run left `IN_PROGRESS` with a `SUCCESS` conclusion.
    fn pr64() -> (Vec<Value>, Vec<Value>) {
        let checks = vec![
            json!({"name": "test", "state": "SUCCESS", "bucket": "pass", "link": "https://github.com/o/r/actions/runs/48507818974/job/8"}),
            json!({"name": "browser", "state": "IN_PROGRESS", "bucket": "pending", "link": BROWSER}),
        ];
        let rollup = vec![
            json!({"__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "SUCCESS", "completedAt": "2026-12-10T08:50:58Z", "detailsUrl": "https://github.com/o/r/actions/runs/48507818974/job/8"}),
            json!({"__typename": "CheckRun", "name": "browser", "status": "IN_PROGRESS", "conclusion": "SUCCESS", "completedAt": "2026-12-10T08:46:38Z", "detailsUrl": BROWSER}),
        ];
        (checks, rollup)
    }

    #[test]
    fn a_pending_check_with_a_conclusion_counts_as_it_after_the_grace() {
        let (mut checks, rollup) = pr64();
        assert_eq!(ci_state_buckets(&checks), "pending");
        assert_eq!(
            settle_stale(&mut checks, &rollup, at("2026-12-10T08:50:00Z")),
            1
        );
        assert_eq!(checks[1]["bucket"], "pass");
        assert_eq!(ci_state_buckets(&checks), "success");
    }

    #[test]
    fn a_conclusion_newer_than_the_grace_still_waits() {
        let (mut checks, rollup) = pr64();
        assert_eq!(
            settle_stale(&mut checks, &rollup, at("2026-12-10T08:47:30Z")),
            0
        );
        assert_eq!(ci_state_buckets(&checks), "pending");
    }

    #[test]
    fn a_check_that_is_really_running_is_still_waited_on() {
        let (mut checks, _) = pr64();
        let running = [
            json!({"name": "browser", "status": "IN_PROGRESS", "conclusion": "", "completedAt": "0001-01-01T00:00:00Z", "detailsUrl": BROWSER}),
        ];
        let later = at("2026-12-10T10:00:00Z");
        assert_eq!(settle_stale(&mut checks, &running, later), 0);
        let no_time = [
            json!({"name": "browser", "status": "IN_PROGRESS", "conclusion": "SUCCESS", "detailsUrl": BROWSER}),
        ];
        assert_eq!(settle_stale(&mut checks, &no_time, later), 0);
        let zero_time = [
            json!({"name": "browser", "status": "IN_PROGRESS", "conclusion": "SUCCESS", "completedAt": "0001-01-01T00:00:00Z", "detailsUrl": BROWSER}),
        ];
        assert_eq!(settle_stale(&mut checks, &zero_time, later), 0);
        assert_eq!(ci_state_buckets(&checks), "pending");
    }

    #[test]
    fn a_stale_conclusion_maps_to_its_bucket() {
        let later = at("2026-12-10T10:00:00Z");
        for (conclusion, bucket) in [
            ("SUCCESS", "pass"),
            ("skipped", "skipping"),
            ("NEUTRAL", "skipping"),
            ("CANCELLED", "cancel"),
            ("FAILURE", "fail"),
            ("TIMED_OUT", "fail"),
            ("STARTUP_FAILURE", "fail"),
            ("ACTION_REQUIRED", "fail"),
        ] {
            let (mut checks, mut rollup) = pr64();
            rollup[1]["conclusion"] = json!(conclusion);
            settle_stale(&mut checks, &rollup, later);
            assert_eq!(checks[1]["bucket"], bucket, "{conclusion}");
        }
        let (mut checks, mut rollup) = pr64();
        rollup[1]["conclusion"] = json!("STALE");
        assert_eq!(settle_stale(&mut checks, &rollup, later), 0);
    }

    #[test]
    fn a_stale_check_is_matched_by_its_link_else_by_its_name() {
        let later = at("2026-12-10T10:00:00Z");
        let (mut checks, mut rollup) = pr64();
        rollup[1]["detailsUrl"] = json!("https://github.com/o/r/actions/runs/1/job/2");
        assert_eq!(settle_stale(&mut checks, &rollup, later), 0);
        let (mut checks, rollup) = pr64();
        checks[1]["link"] = json!("");
        assert_eq!(settle_stale(&mut checks, &rollup, later), 1);
        // a passing or failing check is never touched
        let (mut checks, mut rollup) = pr64();
        checks[1]["bucket"] = json!("fail");
        rollup[1]["conclusion"] = json!("SUCCESS");
        assert_eq!(settle_stale(&mut checks, &rollup, later), 0);
        assert_eq!(checks[1]["bucket"], "fail");
    }

    #[test]
    fn a_job_link_gives_its_run_and_job_ids() {
        let link = "https://github.com/o/r/actions/runs/48340145591/job/135799";
        assert_eq!(actions_job(link), Some((48340145591, 135799)));
        assert_eq!(
            actions_job(&format!("{link}?pr=7")),
            Some((48340145591, 135799))
        );
        assert_eq!(actions_job("https://ci.example.com/build/3"), None);
        assert_eq!(actions_job(""), None);
    }

    #[test]
    fn a_job_never_ran_without_a_runner_and_without_steps() {
        assert!(never_ran(&json!({"runner_name": null, "steps": []})));
        assert!(never_ran(
            &json!({"runner_name": "", "conclusion": "cancelled"})
        ));
        let ran = json!({"runner_name": null, "steps": [{"name": "Set up job"}]});
        assert!(!never_ran(&ran));
        assert!(!never_ran(
            &json!({"runner_name": "GitHub Actions 12", "steps": []})
        ));
    }

    #[test]
    fn a_job_is_queued_with_no_runner_only_while_queued_without_runner_or_steps() {
        assert!(queued_no_runner(
            &json!({"status": "queued", "runner_name": null, "steps": []})
        ));
        assert!(!queued_no_runner(
            &json!({"status": "in_progress", "runner_name": "GitHub Actions 3", "steps": [{"name": "Set up job"}]})
        ));
        assert!(!queued_no_runner(
            &json!({"status": "queued", "runner_name": "GitHub Actions 3", "steps": []})
        ));
        // Waiting on an environment approval, or done: not a runner outage.
        assert!(!queued_no_runner(
            &json!({"status": "waiting", "runner_name": null, "steps": []})
        ));
        assert!(!queued_no_runner(
            &json!({"status": "completed", "conclusion": "cancelled", "runner_name": null, "steps": []})
        ));
    }

    #[test]
    fn failing_checks_are_the_fail_and_cancel_buckets() {
        let checks = [
            json!({"name": "a", "bucket": "fail"}),
            json!({"name": "b", "bucket": "pass"}),
            json!({"name": "c", "bucket": "cancel"}),
            json!({"name": "d", "bucket": "pending"}),
        ];
        let names: Vec<&str> = failing(&checks)
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["a", "c"]);
    }
}
