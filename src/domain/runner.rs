//! Which Actions jobs compete for the same runners (docs/BEHAVIOR.md, A.2.3, T-566). A job
//! queued with no runner while another job of the repo runs on the same runner OS waits on
//! the account's concurrency limit, not on a runner outage.

use serde_json::Value;

/// The `labels` of a job (`gh api .../actions/jobs/<id>`), lowercased.
fn labels(job: &Value) -> Vec<String> {
    job.get("labels")
        .and_then(Value::as_array)
        .map(|l| {
            l.iter()
                .filter_map(Value::as_str)
                .map(str::to_lowercase)
                .collect()
        })
        .unwrap_or_default()
}

/// The runner OS family a label names, for the hosted images (`macos-14`, `ubuntu-latest`,
/// `windows-2022`) and the self-hosted OS labels (`macOS`, `Linux`, `Windows`).
fn os_of(label: &str) -> Option<&'static str> {
    [
        ("macos", "macos"),
        ("ubuntu", "linux"),
        ("linux", "linux"),
        ("windows", "windows"),
    ]
    .into_iter()
    .find(|(prefix, _)| label.starts_with(prefix))
    .map(|(_, os)| os)
}

/// Whether two jobs take their runner from the same pool: the same OS family, or a label
/// in common when neither names an OS.
pub fn same_runner(a: &Value, b: &Value) -> bool {
    let (la, lb) = (labels(a), labels(b));
    let os = |l: &[String]| l.iter().find_map(|x| os_of(x));
    match (os(&la), os(&lb)) {
        (Some(x), Some(y)) => x == y,
        _ => la.iter().any(|x| lb.contains(x)),
    }
}

/// Whether a job has a runner: `in_progress`.
pub fn is_running(job: &Value) -> bool {
    job.get("status").and_then(Value::as_str) == Some("in_progress")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn job(labels: &[&str]) -> Value {
        json!({"labels": labels})
    }

    #[test]
    fn hosted_images_of_one_os_share_their_runners() {
        assert!(same_runner(&job(&["macos-latest"]), &job(&["macos-14"])));
        assert!(same_runner(
            &job(&["ubuntu-24.04"]),
            &job(&["ubuntu-latest"])
        ));
        assert!(same_runner(
            &job(&["self-hosted", "Linux"]),
            &job(&["ubuntu-latest"])
        ));
        assert!(!same_runner(&job(&["macos-15"]), &job(&["ubuntu-latest"])));
        assert!(!same_runner(&job(&["windows-2022"]), &job(&["macos-14"])));
    }

    #[test]
    fn labels_naming_no_os_match_on_a_shared_label() {
        assert!(same_runner(&job(&["gpu", "big"]), &job(&["GPU"])));
        assert!(!same_runner(&job(&["gpu"]), &job(&["arm"])));
        assert!(
            !same_runner(&json!({}), &json!({})),
            "no labels, nothing known"
        );
    }

    #[test]
    fn only_an_in_progress_job_is_running() {
        assert!(is_running(&json!({"status": "in_progress"})));
        assert!(!is_running(&json!({"status": "queued"})));
        assert!(!is_running(&json!({"status": "completed"})));
    }
}
