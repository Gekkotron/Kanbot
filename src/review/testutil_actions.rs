//! The fake GitHub Actions answers of the review tests' world (T-566).

use serde_json::{Value, json};

use super::testutil::World;
use crate::ext::cmd::{CmdOutput, CmdSpec};

/// `gh api repos/bot/r/actions/runs?status=in_progress...`, or the jobs of one of them.
pub(super) fn runs(w: &mut World, spec: &CmdSpec) -> CmdOutput {
    let line = spec.line();
    let run = line
        .split("/runs/")
        .nth(1)
        .and_then(|t| t.split('/').next());
    match run.and_then(|r| r.parse::<i64>().ok()) {
        Some(id) => CmdOutput::ok(json!({"jobs": w.run_jobs[&id]}).to_string()),
        None if w.runs_blips > 0 => {
            w.runs_blips -= 1;
            CmdOutput::fail(1, "HTTP 502")
        }
        None => {
            let mut ids: Vec<&i64> = w.run_jobs.keys().collect();
            ids.sort();
            let runs: Vec<Value> = ids.iter().map(|id| json!({"id": id})).collect();
            CmdOutput::ok(json!({"workflow_runs": runs}).to_string())
        }
    }
}

/// `gh run rerun <run>`: refused `run_refusals[run]` times first for that run, else
/// `rerun_refusals` times first for any run.
pub(super) fn rerun(w: &mut World, spec: &CmdSpec) -> CmdOutput {
    let run = spec
        .line()
        .split_whitespace()
        .find_map(|a| a.parse::<i64>().ok());
    let left = match run.and_then(|r| w.run_refusals.get_mut(&r)) {
        Some(left) => left,
        None => &mut w.rerun_refusals,
    };
    if *left == 0 {
        return CmdOutput::ok("");
    }
    *left -= 1;
    let run = run.unwrap_or(0);
    CmdOutput::fail(
        1,
        format!("run {run} cannot be rerun; it is still in progress"),
    )
}
