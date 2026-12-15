//! The pure part of the review runner: prompts, the verdict, comment texts and the
//! usage-limit detector (docs/BEHAVIOR.md, A.2.3 and A.2.4). No process, no network.

use crate::domain::transient::{Class, classify};
use serde_json::{Value, json};

/// The tools the headless claude may never use, whatever the permission mode.
pub const DENIED_TOOLS: [&str; 3] = [
    "Bash(git push:*)",
    "Bash(gh pr merge:*)",
    "Bash(git rebase:*)",
];

/// The JSON schema of the review verdict, passed to `claude --json-schema`.
pub fn verdict_schema() -> Value {
    json!({
        "type": "object",
        "required": ["findings"],
        "properties": {
            "findings": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["severity", "file", "summary"],
                    "properties": {
                        "severity": {"enum": ["important", "nit"]},
                        "file": {"type": "string"},
                        "line": {"type": ["integer", "null"]},
                        "summary": {"type": "string"}
                    }
                }
            }
        }
    })
}

/// [`verdict_schema`] in the strict form `codex exec --output-schema` needs (OpenAI's
/// strict structured outputs): `additionalProperties: false` on every object, and every
/// property required (`line` is already nullable), each with its `type`.
pub fn strict_verdict_schema() -> Value {
    let mut schema = verdict_schema();
    schema["additionalProperties"] = json!(false);
    let item = &mut schema["properties"]["findings"]["items"];
    item["additionalProperties"] = json!(false);
    item["required"] = json!(["severity", "file", "line", "summary"]);
    item["properties"]["severity"]["type"] = json!("string");
    schema
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub severity: String,
    pub file: String,
    pub line: Option<i64>,
    pub summary: String,
}

/// What the review said: the findings, or why they could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Findings(Vec<Finding>),
    Unreadable(String),
}

/// What a reviewer may never call a nit (T-561): nits are merged as they are, so these must
/// be `important` and go through a fix round.
pub const SEVERITY_RULE: &str = "Credential or secret exposure, data loss and a regression \
of an existing behavior are never 'nit': report them as 'important', so a fix round handles \
them.";

/// The text of the review prompt for a pull request.
pub fn review_prompt(pr_url: &str, pr_number: i64) -> String {
    format!(
        "Review pull request {pr_url} for correctness bugs before it is merged. \
The PR head is checked out in the current directory; read the diff with \
`gh pr diff {pr_number}` and read the surrounding code as needed. \
Look for real defects: logic errors, broken edge cases, crashes, races, data loss, \
security problems, and violations of the repo's CLAUDE.md rules. \
Verify each finding against the code before reporting it. \
Report every finding in the structured output: severity 'important' for a bug that \
must be fixed before merge, 'nit' for anything else (style, minor cleanups). \
{SEVERITY_RULE} An empty findings list means the PR is clean. \
Do not edit any file and do not post anything to GitHub."
    )
}

/// The prompt of a review round after a fix round (T-529): the findings the round before
/// asked to fix and only the change since then, `git diff <old>..<new>`. The rest of the PR
/// was reviewed already; a fresh full review would raise unrelated findings and spend a
/// round on them.
pub fn rereview_prompt(
    pr_url: &str,
    pr_number: i64,
    old: &str,
    new: &str,
    findings_text: &str,
) -> String {
    format!(
        "Re-review pull request {pr_url} after a fix round. The previous review round \
of PR #{pr_number}, at commit {old}, asked to fix these findings:\n{findings_text}\n\
The fix is the change since then; the PR head ({new}) is checked out in the current \
directory: read the change with `git diff {old}..{new}` and read the surrounding code as \
needed. (1) confirm that each finding above is fixed: report one that is not fixed again, \
with severity 'important'. (2) check that change for regressions: logic errors, broken \
edge cases, crashes, races, data loss, security problems, and violations of the repo's \
CLAUDE.md rules. Do not re-review code that change did not touch: the rest of the PR was \
reviewed in the previous round. Verify each finding against the code before reporting it. \
Report every finding in the structured output: severity 'important' for a bug that must be \
fixed before merge, 'nit' for anything else (style, minor cleanups). {SEVERITY_RULE} An \
empty findings list means the findings are fixed and the change is clean. \
Do not edit any file and do not post anything to GitHub."
    )
}

/// The fix prompt: the findings, then the standing instructions.
pub fn fix_prompt(findings_text: &str, coauthor: &str) -> String {
    format!(
        "{findings_text}\n\n\
Fix only these. Run the repo's checks; its dependencies are already installed when \
it has a lockfile, so install nothing else. Run checks in the foreground and wait \
for them to finish: no background tasks or monitors, and do not end your turn while \
anything you started is still running. CI after the push is the real \
verification. Commit your changes (git commit; the \
author identity is already set) with a message ending with the line \
`Co-Authored-By: {coauthor}`. \
Do not push, do not merge, do not rebase, do not post to GitHub."
    )
}

fn text_of(claude: &Value) -> String {
    claude
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(300)
        .collect()
}

/// Why an answer that is a JSON object without a `findings` list is no verdict.
fn not_a_verdict<'a>(keys: impl Iterator<Item = &'a String>) -> String {
    let mut keys: Vec<String> = keys.map(|k| k.chars().take(30).collect()).collect();
    keys.sort();
    keys.truncate(5);
    format!(
        "the reviewer answered with a JSON object without a `findings` list (keys: {}), \
not a verdict",
        keys.join(", ")
    )
}

/// Read the JSON claude printed. Strict: a failed run, a missing `findings` list or any
/// bad item makes the whole verdict unreadable. A boolean is not a line number.
pub fn parse_verdict(claude: &Value) -> Verdict {
    let err = {
        let t = text_of(claude);
        if t.is_empty() {
            "no structured_output".to_string()
        } else {
            t
        }
    };
    if claude
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Verdict::Unreadable(err);
    }
    let out = claude.get("structured_output");
    let Some(raw) = out
        .and_then(|o| o.get("findings"))
        .and_then(Value::as_array)
    else {
        return Verdict::Unreadable(match out.and_then(Value::as_object) {
            // An object with no `findings` at all is no verdict (T-675: a reviewer without
            // tools answered with the arguments of a file read). Name the keys, not the values.
            Some(o) if !o.contains_key("findings") => not_a_verdict(o.keys()),
            _ => err,
        });
    };
    let mut findings = Vec::new();
    for item in raw {
        let sev = item.get("severity").and_then(Value::as_str);
        let file = item.get("file").and_then(Value::as_str);
        let summary = item.get("summary").and_then(Value::as_str);
        match (sev, file, summary) {
            (Some(sev @ ("important" | "nit")), Some(file), Some(summary)) => {
                findings.push(Finding {
                    severity: sev.to_string(),
                    file: file.to_string(),
                    line: item.get("line").and_then(Value::as_i64),
                    summary: summary.to_string(),
                });
            }
            _ => return Verdict::Unreadable(err),
        }
    }
    Verdict::Findings(findings)
}

/// The findings that must be fixed before merge.
pub fn blocking(findings: &[Finding]) -> Vec<Finding> {
    findings
        .iter()
        .filter(|f| f.severity == "important")
        .cloned()
        .collect()
}

fn finding_line(f: &Finding) -> String {
    let at = f.line.map(|l| format!(":{l}")).unwrap_or_default();
    format!("[{}] {}{at} — {}", f.severity, f.file, f.summary)
}

/// `🔍 review round N: clean`, or the header and one line per finding.
pub fn findings_comment(round: u32, findings: &[Finding]) -> String {
    let head = format!("🔍 review round {round}");
    if findings.is_empty() {
        return format!("{head}: clean");
    }
    let mut lines = vec![format!("{head}:")];
    lines.extend(findings.iter().map(finding_line));
    lines.join("\n")
}

/// The finding lines alone, as the fix brief lists them.
pub fn findings_text(findings: &[Finding]) -> String {
    findings
        .iter()
        .map(finding_line)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether claude's output says the account's usage or rate limit was hit.
pub fn is_usage_limit(text: &str) -> bool {
    let f = classify(text);
    matches!(f.class, Class::UsageLimit { .. }) || f.kind == "overloaded"
}

#[cfg(test)]
#[path = "core_tests.rs"]
mod tests;
