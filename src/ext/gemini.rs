//! The `gemini` CLI as a reviewer and fixer: `gemini -p`, JSON `{response, error}` on stdout.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::Cmd;
use super::agent::{
    Agent, AgentError, AgentOut, ReviewReq, agent_fix_prompt, agent_review_prompt, head, limited,
    normalise, run_cli, tail, write_logs,
};
use super::claude::CLAUDE_TIMEOUT;
use crate::domain::provider::Provider;

const STDERR_KEPT: usize = 2000;

pub struct Gemini<'a> {
    cmd: &'a dyn Cmd,
    bin: Option<PathBuf>,
    env: Vec<(String, String)>,
    model: Option<String>,
    timeout: Duration,
}

/// The error text of a `{error}` field: a string, or an object with a `message`.
fn error_text(e: &Value) -> Option<String> {
    match e {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(
            other
                .get("message")
                .and_then(Value::as_str)
                .map_or_else(|| other.to_string(), String::from),
        ),
    }
}

impl<'a> Gemini<'a> {
    pub fn new(
        cmd: &'a dyn Cmd,
        bin: Option<PathBuf>,
        env: Vec<(String, String)>,
        model: Option<String>,
    ) -> Self {
        Gemini {
            cmd,
            bin,
            env,
            model,
            timeout: CLAUDE_TIMEOUT,
        }
    }

    fn call(
        &self,
        mut args: Vec<String>,
        wt: &Path,
        run_dir: &Path,
        stem: &str,
        review: bool,
    ) -> Result<AgentOut, AgentError> {
        if let Some(m) = &self.model {
            args.extend(["-m".into(), m.clone()]);
        }
        let out = run_cli(
            self.cmd,
            self.bin.as_ref(),
            &self.env,
            wt,
            args,
            self.timeout,
        )?;
        write_logs(run_dir, stem, &out.stdout, &out.stderr);
        let parsed = serde_json::from_str::<Value>(&out.stdout).ok();
        let error = parsed
            .as_ref()
            .and_then(|v| v.get("error"))
            .and_then(error_text);
        let failed = out.code != Some(0) || error.is_some();
        if failed
            && let Some(e) = limited(&format!(
                "{}\n{}\n{}",
                error.as_deref().unwrap_or(""),
                out.stderr,
                out.stdout
            ))
        {
            return Err(e);
        }
        let value = match (&parsed, error) {
            (_, Some(e)) => json!({"is_error": true, "result": head(&e, 300)}),
            (Some(v), None) => {
                let response = v.get("response").and_then(Value::as_str).unwrap_or("");
                normalise(response, review)
            }
            (None, None) => {
                let raw = tail(out.stdout.trim(), 300);
                let raw = if raw.is_empty() {
                    tail(out.stderr.trim(), 300)
                } else {
                    raw
                };
                let raw = if raw.is_empty() {
                    "no output".to_string()
                } else {
                    raw
                };
                json!({"is_error": true, "result": raw})
            }
        };
        Ok(AgentOut {
            value,
            rc: out.code,
            stderr: tail(&out.stderr, STDERR_KEPT),
        })
    }
}

impl Agent for Gemini<'_> {
    fn provider(&self) -> Provider {
        Provider::Gemini
    }

    fn review(&self, req: &ReviewReq) -> Result<AgentOut, AgentError> {
        let diff = req.run_dir.join(format!("review-{}.diff", req.n));
        fs::write(&diff, req.diff)
            .map_err(|e| AgentError::Spawn(format!("cannot write diff: {e}")))?;
        let args = vec![
            "-p".to_string(),
            agent_review_prompt(req.pr_url, &diff, req.rereview.as_ref()),
            "--output-format".into(),
            "json".into(),
            "--approval-mode".into(),
            "default".into(),
            "--include-directories".into(),
            req.run_dir.display().to_string(),
        ];
        self.call(
            args,
            req.wt,
            req.run_dir,
            &format!("review-{}", req.n),
            true,
        )
    }

    fn fix(
        &self,
        wt: &Path,
        brief: &str,
        _coauthor: &str,
        run_dir: &Path,
        n: u32,
    ) -> Result<AgentOut, AgentError> {
        let args = vec![
            "-p".to_string(),
            agent_fix_prompt(brief),
            "--output-format".into(),
            "json".into(),
            "--approval-mode".into(),
            "yolo".into(),
        ];
        self.call(args, wt, run_dir, &format!("fix-{n}"), false)
    }

    fn wants_diff(&self) -> bool {
        true
    }

    fn runner_commits(&self) -> bool {
        true
    }
}

#[cfg(test)]
#[path = "gemini_tests.rs"]
mod tests;
