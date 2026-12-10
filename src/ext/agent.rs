//! What every review/fix agent (Claude, Codex, Gemini, the chat APIs) has in common: the
//! answer type, the errors, the trait the review runner calls and the shared prompts.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};

use super::Cmd;
use super::cmd::{CmdOutput, CmdSpec};
use crate::domain::provider::Provider;
use crate::review::core;

const RAW_KEPT: usize = 300;
const LIMIT_KEPT: usize = 200;

/// Why an agent could not give an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentError {
    /// No binary found: the card is blocked with `review: <provider id> CLI not found`.
    Unavailable,
    /// It ran past the timeout and was killed.
    Timeout,
    /// The binary was found but could not be started.
    Spawn(String),
    /// The provider's usage or rate limit was hit.
    Limited(String),
    /// The diff does not fit the model's context.
    TooLarge(String),
    /// The provider refused the credentials (or there are none).
    Rejected(String),
    /// The provider could not be reached or failed on its side.
    Network(String),
}

/// What one invocation produced.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentOut {
    /// `{is_error, result, structured_output?}`.
    pub value: Value,
    /// Exit code; `None` when a signal ended it.
    pub rc: Option<i32>,
    /// The end of stderr.
    pub stderr: String,
}

impl AgentOut {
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

    /// The process failed or the agent reported an error.
    pub fn failed(&self) -> bool {
        self.rc != Some(0) || self.is_error()
    }
}

/// One review call.
pub struct ReviewReq<'r> {
    pub wt: &'r Path,
    pub pr_url: &'r str,
    pub number: i64,
    pub run_dir: &'r Path,
    pub n: u32,
    pub diff: &'r str,
    /// The review prompt the runner built (a full review or a re-review); the agents that
    /// read the PR themselves use it, the ones given the diff text use their own.
    pub prompt: &'r str,
}

/// A reviewer and fixer the runner can call.
pub trait Agent {
    fn provider(&self) -> Provider;
    fn review(&self, req: &ReviewReq) -> Result<AgentOut, AgentError>;
    fn fix(
        &self,
        wt: &Path,
        brief: &str,
        coauthor: &str,
        run_dir: &Path,
        n: u32,
    ) -> Result<AgentOut, AgentError>;
    /// The runner passes the diff text (the agent has no `gh`).
    fn wants_diff(&self) -> bool {
        false
    }
    /// The agent leaves its edits uncommitted and the runner commits them.
    fn runner_commits(&self) -> bool {
        false
    }
}

const REVIEW_RULES: &str = "Look for real defects: logic errors, broken edge cases, crashes, \
races, data loss, security problems, and violations of the repo's CLAUDE.md rules. \
Verify each finding against the code before reporting it. \
Use severity 'important' for a bug that must be fixed before merge, 'nit' for anything \
else (style, minor cleanups). An empty findings list means the PR is clean.";

fn json_only() -> String {
    format!(
        "Answer with only a JSON object matching this schema: {}",
        core::verdict_schema()
    )
}

/// The review prompt of the CLI agents without `gh`: the diff is a file.
pub fn agent_review_prompt(pr_url: &str, diff_path: &Path) -> String {
    format!(
        "Review pull request {pr_url} for correctness bugs before it is merged. \
The PR head is checked out in the current directory; read the diff in {} and read the \
surrounding code as needed. {REVIEW_RULES} \
Do not edit any file and do not post anything to GitHub. {}",
        diff_path.display(),
        json_only()
    )
}

/// The system message of a chat API review.
pub fn chat_system_prompt() -> String {
    format!(
        "You review a pull request diff for correctness bugs before it is merged. \
{REVIEW_RULES} {}",
        json_only()
    )
}

/// The fix prompt of the agents whose edits the runner commits.
pub fn agent_fix_prompt(brief: &str) -> String {
    format!(
        "{brief}\n\n\
Fix only these. Run the repo's checks; its dependencies are already installed when \
it has a lockfile, so install nothing else. Run checks in the foreground and wait \
for them to finish: no background tasks or monitors, and do not end your turn while \
anything you started is still running. CI after the push is the real \
verification. Do not commit: leave your changes in the working tree; the runner commits \
them. Do not push, do not merge, do not rebase, do not post to GitHub."
    )
}

/// The first JSON object in a reply, with or without a ```json fence around it.
pub fn json_in(text: &str) -> Option<Value> {
    text.match_indices('{').find_map(|(i, _)| {
        match serde_json::Deserializer::from_str(&text[i..])
            .into_iter::<Value>()
            .next()
        {
            Some(Ok(v @ Value::Object(_))) => Some(v),
            _ => None,
        }
    })
}

/// The last `n` chars of `s`.
pub(super) fn tail(s: &str, n: usize) -> String {
    let count = s.chars().count();
    s.chars().skip(count.saturating_sub(n)).collect()
}

/// The first `n` chars of `s`.
pub(super) fn head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn limit_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)resource_exhausted|quota exceeded|\b429\b").expect("static regex")
    })
}

/// Whether a failed CLI run's output says a usage limit or quota was hit.
pub(super) fn is_limit(text: &str) -> bool {
    core::is_usage_limit(text) || limit_re().is_match(text)
}

/// The `Limited` error for a failed run whose output `text` says so.
pub(super) fn limited(text: &str) -> Option<AgentError> {
    is_limit(text).then(|| AgentError::Limited(head(text.trim(), LIMIT_KEPT)))
}

/// `{is_error, result, structured_output?}` from an agent's reply text.
pub(super) fn normalise(reply: &str, review: bool) -> Value {
    if !review {
        return json!({"is_error": false, "result": head(reply, RAW_KEPT)});
    }
    match json_in(reply) {
        Some(v) => {
            json!({"is_error": false, "result": head(reply, RAW_KEPT), "structured_output": v})
        }
        None => {
            let raw = head(reply.trim(), RAW_KEPT);
            let raw = if raw.is_empty() {
                "no output".into()
            } else {
                raw
            };
            json!({"is_error": true, "result": raw})
        }
    }
}

/// Run one CLI agent in `wt`; the same errors for every binary.
pub(super) fn run_cli(
    cmd: &dyn Cmd,
    bin: Option<&PathBuf>,
    env: &[(String, String)],
    wt: &Path,
    args: Vec<String>,
    timeout: Duration,
) -> Result<CmdOutput, AgentError> {
    let bin = bin.ok_or(AgentError::Unavailable)?;
    let mut spec = CmdSpec::new(bin).args(args).cwd(wt).timeout(timeout);
    for (k, v) in env {
        spec = spec.env(k, v);
    }
    let out = cmd
        .run(&spec)
        .map_err(|e| AgentError::Spawn(e.to_string()))?;
    if out.timed_out {
        return Err(AgentError::Timeout);
    }
    Ok(out)
}

/// The raw files stay in the run dir for whoever debugs a review; best effort.
pub(super) fn write_logs(run_dir: &Path, stem: &str, json: &str, stderr: &str) {
    let _ = fs::write(run_dir.join(format!("{stem}.json")), json);
    let _ = fs::write(run_dir.join(format!("{stem}.log")), stderr);
}

#[cfg(test)]
#[path = "agent_tests.rs"]
mod tests;
