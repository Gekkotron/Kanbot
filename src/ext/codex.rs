//! The `codex` CLI as a reviewer and fixer: `codex exec`, reply read from the `-o` file.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::Cmd;
use super::agent::{
    Agent, AgentError, AgentOut, ReviewReq, agent_fix_prompt, agent_review_prompt, limited,
    normalise, run_cli, tail, write_logs,
};
use super::claude::CLAUDE_TIMEOUT;
use crate::domain::provider::Provider;
use crate::review::core;

const STDERR_KEPT: usize = 2000;

#[derive(Clone, Copy)]
struct Run<'r> {
    wt: &'r Path,
    run_dir: &'r Path,
    stem: &'r str,
    review: bool,
}

pub struct Codex<'a> {
    cmd: &'a dyn Cmd,
    bin: Option<PathBuf>,
    env: Vec<(String, String)>,
    model: Option<String>,
    timeout: Duration,
}

impl<'a> Codex<'a> {
    pub fn new(
        cmd: &'a dyn Cmd,
        bin: Option<PathBuf>,
        env: Vec<(String, String)>,
        model: Option<String>,
    ) -> Self {
        Codex {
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
        prompt: String,
        run: &Run,
    ) -> Result<AgentOut, AgentError> {
        let Run {
            wt,
            run_dir,
            stem,
            review,
        } = *run;
        let out_file = run_dir.join(format!("{stem}.out"));
        // A retry shares the stem: a run that writes no reply must not read the last one's.
        let _ = fs::remove_file(&out_file);
        args.push("-o".into());
        args.push(out_file.display().to_string());
        if let Some(m) = &self.model {
            args.extend(["-m".into(), m.clone()]);
        }
        // A brief may start with "-" (a markdown bullet): it must not be read as a flag.
        args.push("--".into());
        args.push(prompt);
        let out = run_cli(
            self.cmd,
            self.bin.as_ref(),
            &self.env,
            wt,
            args,
            self.timeout,
        )?;
        let reply = fs::read_to_string(&out_file).unwrap_or_default();
        write_logs(run_dir, stem, &reply, &out.stderr);
        let failed = out.code != Some(0);
        if failed && let Some(e) = limited(None, &out.stderr) {
            return Err(e);
        }
        let value = if failed && reply.trim().is_empty() {
            let why = tail(out.stderr.trim(), 300);
            serde_json::json!({"is_error": true, "result": why})
        } else {
            normalise(&reply, review)
        };
        Ok(AgentOut {
            value,
            rc: out.code,
            stderr: tail(&out.stderr, STDERR_KEPT),
        })
    }
}

impl Agent for Codex<'_> {
    fn provider(&self) -> Provider {
        Provider::Codex
    }

    fn review(&self, req: &ReviewReq) -> Result<AgentOut, AgentError> {
        let stem = req.stem();
        let diff = req.run_dir.join(format!("{stem}.diff"));
        let schema = req.run_dir.join("verdict-schema.json");
        fs::write(&diff, req.diff)
            .map_err(|e| AgentError::Spawn(format!("cannot write diff: {e}")))?;
        // Codex sends it as a strict OpenAI schema; Claude's lax one would be refused.
        fs::write(&schema, core::strict_verdict_schema().to_string())
            .map_err(|e| AgentError::Spawn(format!("cannot write schema: {e}")))?;
        let args = [
            "exec",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
            "--output-schema",
        ]
        .map(String::from)
        .into_iter()
        .chain([schema.display().to_string()])
        .collect();
        let run = Run {
            wt: req.wt,
            run_dir: req.run_dir,
            stem: &stem,
            review: true,
        };
        let prompt = agent_review_prompt(req.pr_url, &diff, req.rereview.as_ref());
        self.call(args, prompt, &run)
    }

    fn fix(
        &self,
        wt: &Path,
        brief: &str,
        _coauthor: &str,
        run_dir: &Path,
        n: u32,
    ) -> Result<AgentOut, AgentError> {
        let args = [
            "exec",
            "--skip-git-repo-check",
            "--sandbox",
            "workspace-write",
            "-c",
            "sandbox_workspace_write.network_access=true",
        ]
        .map(String::from)
        .to_vec();
        let stem = format!("fix-{n}");
        let run = Run {
            wt,
            run_dir,
            stem: &stem,
            review: false,
        };
        self.call(args, agent_fix_prompt(brief), &run)
    }

    fn wants_diff(&self) -> bool {
        true
    }

    fn runner_commits(&self) -> bool {
        true
    }
}

#[cfg(test)]
#[path = "codex_tests.rs"]
mod tests;
