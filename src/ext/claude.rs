//! The `claude` command line as the review runner uses it (docs/BEHAVIOR.md, A.2.4):
//! finding the binary and one headless invocation, run in the PR checkout.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::Cmd;
use super::cmd::CmdSpec;
use crate::review::core;

pub const CLAUDE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const STDERR_KEPT: usize = 2000;
const RAW_KEPT: usize = 300;

/// Why claude could not give an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaudeError {
    /// No binary found: the card is blocked with `review: claude CLI not found`.
    Unavailable,
    /// It ran past the timeout and was killed.
    Timeout,
    /// The binary was found but could not be started.
    Spawn(String),
}

/// What one invocation produced.
#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeOut {
    /// The JSON object claude printed, or `{is_error: true, result: <tail>}`.
    pub value: Value,
    /// Exit code; `None` when a signal ended it.
    pub rc: Option<i32>,
    /// The end of stderr.
    pub stderr: String,
}

impl ClaudeOut {
    pub fn is_error(&self) -> bool {
        self.value
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn result(&self) -> &str {
        self.value
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    /// The process failed or claude reported an error.
    pub fn failed(&self) -> bool {
        self.rc != Some(0) || self.is_error()
    }
}

fn executable(p: &Path) -> bool {
    fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// `$CLAUDE_BIN`, else `~/.local/bin/claude` when executable, else `which claude`, else the
/// newest `claude.app` of the desktop app. `None` when there is none.
pub fn resolve_bin(
    cmd: &dyn Cmd,
    path: &str,
    claude_bin: Option<&str>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(b) = claude_bin.filter(|b| !b.is_empty()) {
        return Some(PathBuf::from(b));
    }
    if let Some(local) = home.map(|h| h.join(".local/bin/claude"))
        && executable(&local)
    {
        return Some(local);
    }
    let which = CmdSpec::new("which")
        .arg("claude")
        .env("PATH", path)
        .timeout(Duration::from_secs(10));
    if let Ok(out) = cmd.run(&which)
        && out.success()
        && !out.stdout.trim().is_empty()
    {
        return Some(PathBuf::from(out.stdout.trim()));
    }
    let root = home?.join("Library/Application Support/Claude/claude-code");
    let mut apps: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(root)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|d| {
            let app = d.path().join("claude.app/Contents/MacOS/claude");
            let modified = d.metadata().ok()?.modified().ok()?;
            executable(&app).then_some((modified, app))
        })
        .collect();
    apps.sort_by_key(|a| std::cmp::Reverse(a.0));
    apps.into_iter().next().map(|(_, p)| p)
}

/// The last `n` chars of `s`.
fn tail(s: &str, n: usize) -> String {
    let count = s.chars().count();
    s.chars().skip(count.saturating_sub(n)).collect()
}

/// claude run through a [`Cmd`], with the environment the review gives it (GitHub token,
/// tool dirs on `PATH`, git identity).
pub struct Claude<'a> {
    cmd: &'a dyn Cmd,
    bin: Option<PathBuf>,
    env: Vec<(String, String)>,
    model: Option<String>,
    timeout: Duration,
}

impl<'a> Claude<'a> {
    pub fn new(
        cmd: &'a dyn Cmd,
        bin: Option<PathBuf>,
        env: Vec<(String, String)>,
        model: Option<String>,
    ) -> Self {
        Claude {
            cmd,
            bin,
            env,
            model,
            timeout: CLAUDE_TIMEOUT,
        }
    }

    /// The `--model` the calls get, when one is set.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// A review with `prompt` (a full review or a re-review, `review::core`): reads the
    /// diff, answers with findings in the structured output.
    pub fn review(
        &self,
        wt: &Path,
        prompt: &str,
        run_dir: &Path,
        n: u32,
    ) -> Result<ClaudeOut, ClaudeError> {
        let mut args = vec![
            "-p".to_string(),
            prompt.to_string(),
            "--output-format".into(),
            "json".into(),
            "--json-schema".into(),
            core::verdict_schema().to_string(),
            "--permission-mode".into(),
            "dontAsk".into(),
            "--allowedTools".into(),
        ];
        args.extend(["Bash", "Read", "Grep", "Glob"].map(String::from));
        args.push("--disallowedTools".into());
        args.extend(core::DENIED_TOOLS.map(String::from));
        self.call(&args, wt, run_dir, &format!("review-{n}"))
    }

    /// A fix round: edits and commits, never pushes.
    pub fn fix(
        &self,
        wt: &Path,
        brief: &str,
        coauthor: &str,
        run_dir: &Path,
        n: u32,
    ) -> Result<ClaudeOut, ClaudeError> {
        let mut args = vec![
            "-p".to_string(),
            core::fix_prompt(brief, coauthor),
            "--output-format".into(),
            "json".into(),
            "--permission-mode".into(),
            "dontAsk".into(),
            "--allowedTools".into(),
        ];
        args.extend(["Bash", "Read", "Edit", "Write", "Grep", "Glob"].map(String::from));
        args.push("--disallowedTools".into());
        args.extend(core::DENIED_TOOLS.map(String::from));
        self.call(&args, wt, run_dir, &format!("fix-{n}"))
    }

    fn call(
        &self,
        args: &[String],
        wt: &Path,
        run_dir: &Path,
        stem: &str,
    ) -> Result<ClaudeOut, ClaudeError> {
        let bin = self.bin.as_ref().ok_or(ClaudeError::Unavailable)?;
        let mut spec = CmdSpec::new(bin).args(args).cwd(wt).timeout(self.timeout);
        if let Some(m) = &self.model {
            spec = spec.args(["--model", m]);
        }
        for (k, v) in &self.env {
            spec = spec.env(k, v);
        }
        let out = self
            .cmd
            .run(&spec)
            .map_err(|e| ClaudeError::Spawn(e.to_string()))?;
        if out.timed_out {
            return Err(ClaudeError::Timeout);
        }
        // The raw files stay in the run dir for whoever debugs a review; best effort.
        let _ = fs::write(run_dir.join(format!("{stem}.json")), &out.stdout);
        let _ = fs::write(run_dir.join(format!("{stem}.log")), &out.stderr);
        let value = match serde_json::from_str::<Value>(&out.stdout) {
            Ok(v @ Value::Object(_)) => v,
            _ => {
                let raw = tail(&out.stdout, RAW_KEPT);
                let raw = if raw.is_empty() {
                    "no output".to_string()
                } else {
                    raw
                };
                json!({"is_error": true, "result": raw})
            }
        };
        Ok(ClaudeOut {
            value,
            rc: out.code,
            stderr: tail(&out.stderr, STDERR_KEPT),
        })
    }
}

#[cfg(test)]
#[path = "claude_tests.rs"]
mod tests;
