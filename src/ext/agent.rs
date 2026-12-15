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
use crate::review::core::{self, SEVERITY_RULE};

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

/// What a re-review round checks (T-529): the findings the round before asked to fix and
/// the fix, the range `old..new`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rescope<'r> {
    pub old: &'r str,
    pub new: &'r str,
    /// The finding lines, as the fix brief lists them.
    pub findings: &'r str,
}

/// One review call.
pub struct ReviewReq<'r> {
    pub wt: &'r Path,
    pub pr_url: &'r str,
    pub number: i64,
    pub run_dir: &'r Path,
    pub n: u32,
    /// The diff to review: `origin/<base>...HEAD`, or `old..new` in a re-review.
    pub diff: &'r str,
    /// The review prompt the runner built (a full review or a re-review); the agents that
    /// read the PR themselves use it, the ones given the diff text build their own from
    /// `rereview`.
    pub prompt: &'r str,
    /// `Some` in a re-review round.
    pub rereview: Option<Rescope<'r>>,
    /// The fixer reviewing in place of a reviewer that could not (A.2.11 fallback).
    pub fallback: bool,
}

impl ReviewReq<'_> {
    /// The name of the call's files in the run dir: `review-<n>`, or `review-<n>-fallback`
    /// for the fallback reviewer, so the first reviewer's raw output stays.
    pub fn stem(&self) -> String {
        if self.fallback {
            format!("review-{}-fallback", self.n)
        } else {
            format!("review-{}", self.n)
        }
    }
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
    /// The `--model` its calls get, when one is set; a call's token record falls back to it.
    fn model(&self) -> Option<&str> {
        None
    }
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

/// Said to the chat APIs: they get the diff and nothing else, so an answer that asks to read
/// a file is no verdict (T-675).
const NO_TOOLS: &str = "You have no tools and cannot read files or browse: the diff and the \
repository rules below are all you get, so never answer with a tool call or a request for more \
context. Judge from the diff; report only what it shows.";

fn json_only() -> String {
    format!(
        "Answer with only a JSON object matching this schema: {}",
        core::verdict_schema()
    )
}

const RECHECK_RULES: &str = "(1) confirm that each listed finding is fixed: report one that \
is not fixed again, with severity 'important'. (2) check the fix for regressions: logic \
errors, broken edge cases, crashes, races, data loss, security problems, and violations of \
the repo's CLAUDE.md rules. Do not re-review code the fix did not touch: the rest of the PR \
was reviewed in the previous round. Verify each finding against the code before reporting \
it. Use severity 'important' for a bug that must be fixed before merge, 'nit' for anything \
else (style, minor cleanups). An empty findings list means the findings are fixed and the \
fix is clean.";

/// The review prompt of the CLI agents without `gh`: the diff is a file, the whole PR's or,
/// in a re-review, only the fix's.
pub fn agent_review_prompt(pr_url: &str, diff_path: &Path, rereview: Option<&Rescope>) -> String {
    let path = diff_path.display();
    let json = json_only();
    match rereview {
        None => format!(
            "Review pull request {pr_url} for correctness bugs before it is merged. \
The PR head is checked out in the current directory; read the diff in {path} and read the \
surrounding code as needed. {REVIEW_RULES} {SEVERITY_RULE} \
Do not edit any file and do not post anything to GitHub. {json}"
        ),
        Some(r) => format!(
            "Re-review pull request {pr_url} after a fix round. The previous review round, \
at commit {old}, asked to fix these findings:\n{findings}\n\
The fix is the change since then; the PR head ({new}) is checked out in the current \
directory: read that change (`git diff {old}..{new}`) in {path} and read the surrounding \
code as needed. {RECHECK_RULES} {SEVERITY_RULE} \
Do not edit any file and do not post anything to GitHub. {json}",
            old = r.old,
            new = r.new,
            findings = r.findings,
        ),
    }
}

/// The system message of a chat API review, or of a re-review of a fix.
pub fn chat_system_prompt(rereview: bool) -> String {
    if rereview {
        return format!(
            "You re-review a pull request after a fix round: you get the findings the \
previous review round asked to fix and the diff of only that fix. {RECHECK_RULES} \
{SEVERITY_RULE} {NO_TOOLS} {}",
            json_only()
        );
    }
    format!(
        "You review a pull request diff for correctness bugs before it is merged. \
{REVIEW_RULES} {SEVERITY_RULE} {NO_TOOLS} {}",
        json_only()
    )
}

/// The user message of a chat API review: the diff, after the findings to confirm in a
/// re-review; `rules` is the CLAUDE.md block (or empty).
pub fn chat_user_prompt(
    pr_url: &str,
    rules: &str,
    diff: &str,
    rereview: Option<&Rescope>,
) -> String {
    match rereview {
        None => format!("Pull request {pr_url}\n\n{rules}Diff:\n{diff}"),
        Some(r) => format!(
            "Pull request {pr_url}\n\n{rules}Findings to confirm fixed (previous review \
round, at commit {old}):\n{findings}\n\nDiff of the fix ({old}..{new}):\n{diff}",
            old = r.old,
            new = r.new,
            findings = r.findings,
        ),
    }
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

/// A CLI's own error line: Codex's `ERROR`/`FATAL` at its start, after an optional
/// `[timestamp]`, or Gemini's `[API Error: …]` and `Error when talking to Gemini API`.
/// `error:` and `Error:` are left out: compilers, test runners and Node print them, and the
/// agent's transcript quotes their output (`Error: Request failed with status code 429`).
fn error_line_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^\s*(?:\[[^\]]*\]\s*)?(?:ERROR|FATAL)\b|^\s*\[API Error|^\s*Error when talking to Gemini API",
        )
        .expect("static regex")
    })
}

/// The lines of a CLI's stderr that report its own failure: its error lines and its last
/// non-empty line, where a CLI says why it stopped. The rest is the agent's transcript, which
/// may quote the diff or test logs.
pub(super) fn error_lines(stderr: &str) -> String {
    let lines: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
    let last = lines.len().saturating_sub(1);
    lines
        .iter()
        .enumerate()
        .filter(|(i, l)| *i == last || error_line_re().is_match(l))
        .map(|(_, l)| l.trim())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether a failed CLI run's error text says a usage limit or quota was hit.
pub(super) fn is_limit(text: &str) -> bool {
    // Local on purpose: the input is already filtered to the CLI's own error lines, so a bare
    // 429 is safe here; the shared classifier binds 429 to context because it also reads prose.
    static BARE_429: OnceLock<Regex> = OnceLock::new();
    core::is_usage_limit(text)
        || BARE_429
            .get_or_init(|| Regex::new(r"\b429\b").expect("static regex"))
            .is_match(text)
}

/// The `Limited` error for a failed run whose own error says so: `error`, the error the CLI
/// reported (Gemini's JSON `error`), and the [`error_lines`] of its `stderr`; never the
/// transcript or the reply.
pub(super) fn limited(error: Option<&str>, stderr: &str) -> Option<AgentError> {
    let text = format!("{}\n{}", error.unwrap_or(""), error_lines(stderr));
    is_limit(&text).then(|| AgentError::Limited(head(text.trim(), LIMIT_KEPT)))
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
