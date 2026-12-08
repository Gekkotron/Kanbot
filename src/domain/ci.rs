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
}
