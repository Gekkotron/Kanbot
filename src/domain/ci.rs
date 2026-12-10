//! CI state of a pull request, derived from two inputs (docs/BEHAVIOR.md, A.0 and A.1.3):
//! the `statusCheckRollup` of `gh pr view` (the sync) and the buckets of `gh pr checks` (the
//! review). Both give `none`, `pending`, `success` or `failure`.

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
