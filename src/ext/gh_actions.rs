//! The repo's running Actions jobs, through `gh api` (docs/BEHAVIOR.md, A.2.3, T-566): a job
//! queued with no runner beside them waits on the account's concurrency limit.

use serde_json::Value;

use super::gh::Gh;
use super::gh_pr::repo_of;

fn parse(text: &str, key: &str) -> Result<Vec<Value>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("gh gave bad JSON: {e}"))?;
    Ok(v.get(key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

impl Gh<'_> {
    /// The jobs of every in-progress run of the PR repo:
    /// `gh api repos/<o/r>/actions/runs?status=in_progress&per_page=100`, then
    /// `gh api repos/<o/r>/actions/runs/<id>/jobs?per_page=100` for each run. Any failed
    /// read is an error.
    pub fn in_progress_jobs(&self, url: &str) -> Result<Vec<Value>, String> {
        let repo = repo_of(url);
        let runs = self.must(&[
            "api",
            &format!("repos/{repo}/actions/runs?status=in_progress&per_page=100"),
        ])?;
        let mut jobs = Vec::new();
        for run in parse(&runs, "workflow_runs")? {
            let Some(id) = run.get("id").and_then(Value::as_i64) else {
                continue;
            };
            let text = self.must(&[
                "api",
                &format!("repos/{repo}/actions/runs/{id}/jobs?per_page=100"),
            ])?;
            jobs.extend(parse(&text, "jobs")?);
        }
        Ok(jobs)
    }
}

#[cfg(test)]
mod tests {
    use crate::ext::FakeCmd;
    use crate::ext::cmd::CmdOutput;
    use crate::ext::gh::Gh;

    const URL: &str = "https://github.com/o/r/pull/7";
    const RUNS: &str = "gh api repos/o/r/actions/runs?status=in_progress&per_page=100";

    #[test]
    fn the_jobs_of_every_in_progress_run_are_read() {
        let fake = FakeCmd::new();
        fake.on(
            RUNS,
            CmdOutput::ok(r#"{"total_count":2,"workflow_runs":[{"id":5},{"id":6}]}"#),
        );
        fake.on(
            "gh api repos/o/r/actions/runs/5/jobs?per_page=100",
            CmdOutput::ok(r#"{"jobs":[{"id":50,"status":"in_progress"}]}"#),
        );
        fake.on(
            "gh api repos/o/r/actions/runs/6/jobs?per_page=100",
            CmdOutput::ok(r#"{"jobs":[{"id":60,"status":"queued"},{"id":61}]}"#),
        );
        let g = Gh::new(&fake, "/bin".into(), Some("bot".into()));
        let ids: Vec<i64> = g
            .in_progress_jobs(URL)
            .unwrap()
            .iter()
            .map(|j| j["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, [50, 60, 61]);
    }

    #[test]
    fn a_failed_read_is_an_error() {
        let fake = FakeCmd::new();
        fake.on(RUNS, CmdOutput::ok(r#"{"workflow_runs":[{"id":5}]}"#));
        fake.on(
            "gh api repos/o/r/actions/runs/5/jobs",
            CmdOutput::fail(1, "HTTP 502"),
        );
        let g = Gh::new(&fake, "/bin".into(), Some("bot".into()));
        assert_eq!(
            g.in_progress_jobs(URL).unwrap_err(),
            "gh api repos/o/r/actions/runs/5/jobs?per_page=100 failed: HTTP 502"
        );
        let fake = FakeCmd::new();
        fake.on(RUNS, CmdOutput::ok("not json"));
        let g = Gh::new(&fake, "/bin".into(), Some("bot".into()));
        assert!(g.in_progress_jobs(URL).unwrap_err().contains("bad JSON"));
    }
}
