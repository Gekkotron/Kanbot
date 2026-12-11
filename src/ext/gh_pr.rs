//! The `gh` calls of the review runner (docs/BEHAVIOR.md, A.2.3 and A.4): the PR with its
//! files, checks, reruns, merge methods and the merge itself. They share the token and the
//! `Cmd` of [`Gh`], with a longer timeout than the sync's calls.

use std::sync::OnceLock;
use std::time::Duration;

use chrono::Utc;
use regex::Regex;
use serde_json::Value;

use super::cmd::{CmdOutput, CmdSpec};
use super::gh::Gh;
use super::gh_net::is_network_error;
use crate::domain::ci;

const REVIEW_GH_TIMEOUT: Duration = Duration::from_secs(120);
const TOKEN_TIMEOUT: Duration = Duration::from_secs(30);
const LOG_TAIL: usize = 1500;
const BAD_RUN: [&str; 3] = ["failure", "cancelled", "timed_out"];

/// A pull request as the review reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pr {
    pub number: i64,
    /// `OPEN`, `MERGED` or `CLOSED`.
    pub state: String,
    pub is_draft: bool,
    pub head_ref_name: String,
    pub head_ref_oid: String,
    pub base_ref_name: String,
    /// `MERGEABLE`, `CONFLICTING` or `UNKNOWN`.
    pub mergeable: String,
    pub files: Vec<String>,
    /// All changed files; GitHub lists at most 100 of them in `files`.
    pub changed_files: i64,
}

/// How `gh pr merge` ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    Merged,
    /// `--match-head-commit` refused: the branch moved.
    HeadMoved(String),
    Refused(String),
}

fn str_of(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn first_chars(s: &str, n: usize) -> String {
    s.trim().chars().take(n).collect()
}

fn last_chars(s: &str, n: usize) -> String {
    let count = s.chars().count();
    s.chars().skip(count.saturating_sub(n)).collect()
}

/// `owner/repo` of a PR URL.
pub fn repo_of(url: &str) -> String {
    url.split('/').skip(3).take(2).collect::<Vec<_>>().join("/")
}

fn no_checks() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)no checks reported").expect("static regex"))
}

fn head_moved() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)head branch was modified|head commit").expect("static regex")
    })
}

impl Gh<'_> {
    /// Read `gh auth token -u <user>` once and keep it for every later call. A missing user
    /// or a refusal is an error: the review never runs under another login.
    pub fn review_token(&self) -> Result<String, String> {
        let user = self
            .user
            .clone()
            .ok_or_else(|| "no GitHub user configured".to_string())?;
        let spec = self
            .base()
            .args(["auth", "token", "-u", &user])
            .timeout(TOKEN_TIMEOUT);
        let out = self
            .cmd
            .run(&spec)
            .map_err(|e| format!("no gh token for {user}: gh not runnable ({e})"))?;
        let token = out.stdout.trim().to_string();
        if !out.success() || token.is_empty() {
            return Err(format!(
                "no gh token for {user}: {}",
                first_chars(&out.stderr, 200)
            ));
        }
        *self.token.lock().unwrap_or_else(|e| e.into_inner()) = Some(token.clone());
        Ok(token)
    }

    /// The token env of every review call: read by [`Gh::review_token`] already.
    pub fn token_env(&self) -> Option<String> {
        self.token
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .filter(|t| !t.is_empty())
    }

    /// One review call; a failure that says the network or GitHub failed for a moment is
    /// tried again after each of the `net_pauses`.
    fn run(&self, args: &[&str]) -> Result<CmdOutput, String> {
        let mut out = self.run_once(args)?;
        for pause in &self.net_pauses {
            if out.success() || !is_network_error(&out.stderr) {
                break;
            }
            tracing::warn!(
                "gh {}: network error, trying again in {}s: {}",
                args[..2.min(args.len())].join(" "),
                pause.as_secs(),
                first_chars(&out.stderr, 200)
            );
            std::thread::sleep(*pause);
            out = self.run_once(args)?;
        }
        Ok(out)
    }

    fn run_once(&self, args: &[&str]) -> Result<CmdOutput, String> {
        let mut spec: CmdSpec = self.base().args(args).timeout(REVIEW_GH_TIMEOUT);
        if let Some(t) = self.token_env() {
            spec = spec.env("GH_TOKEN", t);
        }
        self.cmd
            .run(&spec)
            .map_err(|e| format!("gh not runnable ({e})"))
    }

    pub(super) fn must(&self, args: &[&str]) -> Result<String, String> {
        let out = self.run(args)?;
        if !out.success() {
            let text = if out.stderr.trim().is_empty() {
                &out.stdout
            } else {
                &out.stderr
            };
            return Err(format!(
                "gh {} failed: {}",
                args[..2.min(args.len())].join(" "),
                first_chars(text, 300)
            ));
        }
        Ok(out.stdout)
    }

    /// `gh pr view <url> --json number,state,isDraft,headRefName,headRefOid,baseRefName,
    /// mergeable,url,files,changedFiles`.
    pub fn pr(&self, url: &str) -> Result<Pr, String> {
        let fields = "number,state,isDraft,headRefName,headRefOid,baseRefName,mergeable,url,files,changedFiles";
        let text = self.must(&["pr", "view", url, "--json", fields])?;
        let v: Value = serde_json::from_str(&text).map_err(|e| format!("gh gave bad JSON: {e}"))?;
        let files: Vec<String> = v
            .get("files")
            .and_then(Value::as_array)
            .map(|fs| {
                fs.iter()
                    .filter_map(|f| f.get("path").and_then(Value::as_str).map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let changed = v
            .get("changedFiles")
            .and_then(Value::as_i64)
            .filter(|n| *n != 0)
            .unwrap_or(files.len() as i64);
        Ok(Pr {
            number: v.get("number").and_then(Value::as_i64).unwrap_or(0),
            state: str_of(&v, "state"),
            is_draft: v.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
            head_ref_name: str_of(&v, "headRefName"),
            head_ref_oid: str_of(&v, "headRefOid"),
            base_ref_name: str_of(&v, "baseRefName"),
            mergeable: str_of(&v, "mergeable"),
            files,
            changed_files: changed,
        })
    }

    /// `gh pr checks <url> --json name,state,bucket,link`. The exit code is nonzero while checks
    /// are pending or failing, so stdout is read whatever it is; "no checks reported" is an
    /// empty list. Pending checks GitHub left in progress after their run concluded are
    /// settled from the rollup ([`ci::settle_stale`]).
    pub fn checks(&self, url: &str) -> Result<Vec<Value>, String> {
        let out = self.run(&["pr", "checks", url, "--json", "name,state,bucket,link"])?;
        if let Ok(Value::Array(mut list)) = serde_json::from_str::<Value>(&out.stdout) {
            self.settle_stale(url, &mut list);
            return Ok(list);
        }
        if no_checks().is_match(&format!("{}{}", out.stdout, out.stderr)) {
            return Ok(Vec::new());
        }
        let text = if out.stderr.trim().is_empty() {
            &out.stdout
        } else {
            &out.stderr
        };
        Err(format!(
            "gh pr checks failed (rc={}): {}",
            out.code.map_or("signal".to_string(), |c| c.to_string()),
            first_chars(text, 300)
        ))
    }

    /// When a check is pending, `gh pr view <url> --json statusCheckRollup` and settle the
    /// checks whose run already has a conclusion (T-520). Best effort: a failed read leaves
    /// them pending.
    fn settle_stale(&self, url: &str, checks: &mut [Value]) {
        if !checks
            .iter()
            .any(|c| c.get("bucket").and_then(Value::as_str) == Some("pending"))
        {
            return;
        }
        let rollup = match self.must(&["pr", "view", url, "--json", "statusCheckRollup"]) {
            Ok(text) => serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| {
                    v.get("statusCheckRollup")
                        .and_then(Value::as_array)
                        .cloned()
                })
                .unwrap_or_default(),
            Err(e) => {
                tracing::debug!("statusCheckRollup of {url} not read: {e}");
                return;
            }
        };
        let settled = ci::settle_stale(checks, &rollup, Utc::now());
        if settled > 0 {
            tracing::warn!(
                "{url}: {settled} check(s) GitHub left in progress already concluded, counted as concluded"
            );
        }
    }

    /// The workflow runs on the PR's head commit: only the bad ones when `only_bad`.
    fn runs(&self, url: &str, only_bad: bool) -> Result<Vec<i64>, String> {
        let pr = self.pr(url)?;
        let text = self.must(&[
            "run",
            "list",
            "-R",
            &repo_of(url),
            "--branch",
            &pr.head_ref_name,
            "--json",
            "databaseId,conclusion,headSha",
        ])?;
        let runs: Vec<Value> =
            serde_json::from_str(&text).map_err(|e| format!("gh gave bad JSON: {e}"))?;
        Ok(runs
            .iter()
            .filter(|r| r.get("headSha").and_then(Value::as_str) == Some(pr.head_ref_oid.as_str()))
            .filter(|r| {
                !only_bad
                    || r.get("conclusion")
                        .and_then(Value::as_str)
                        .is_some_and(|c| BAD_RUN.contains(&c))
            })
            .filter_map(|r| r.get("databaseId").and_then(Value::as_i64))
            .collect())
    }

    /// `gh run rerun <id> --failed -R <o/r>` for each bad run of the head commit.
    pub fn rerun_failed(&self, url: &str) -> Result<(), String> {
        let repo = repo_of(url);
        for id in self.runs(url, true)? {
            // A rerun that gh refuses is not worth stopping the review for.
            let _ = self.run(&["run", "rerun", &id.to_string(), "--failed", "-R", &repo]);
        }
        Ok(())
    }

    /// `gh api repos/<o/r>/actions/jobs/<id>`: one Actions job, with its `runner_name`
    /// and `steps`.
    pub fn job(&self, url: &str, id: i64) -> Result<Value, String> {
        let path = format!("repos/{}/actions/jobs/{id}", repo_of(url));
        let text = self.must(&["api", &path])?;
        serde_json::from_str(&text).map_err(|e| format!("gh gave bad JSON: {e}"))
    }

    /// `gh run rerun <id> --failed -R <o/r>` for one run.
    pub fn rerun_run(&self, url: &str, id: i64) -> Result<(), String> {
        let id = id.to_string();
        self.must(&["run", "rerun", &id, "--failed", "-R", &repo_of(url)])
            .map(|_| ())
    }

    /// `gh run cancel <id> -R <o/r>`: cancel one run (GitHub cancels no single job).
    pub fn cancel_run(&self, url: &str, id: i64) -> Result<(), String> {
        let id = id.to_string();
        self.must(&["run", "cancel", &id, "-R", &repo_of(url)])
            .map(|_| ())
    }

    /// The end of `gh run view <id> --log-failed -R <o/r>` of each bad run, one per line block.
    pub fn failed_logs(&self, url: &str) -> Result<String, String> {
        let repo = repo_of(url);
        let mut parts = Vec::new();
        for id in self.runs(url, true)? {
            let out = self.run(&["run", "view", &id.to_string(), "--log-failed", "-R", &repo])?;
            let text = if out.stdout.is_empty() {
                &out.stderr
            } else {
                &out.stdout
            };
            parts.push(last_chars(&super::plain::plain(text), LOG_TAIL));
        }
        Ok(parts.join("\n"))
    }

    /// The merge methods the repository allows, in the order `merge`, `squash` (never
    /// rebase). `gh api repos/<o/r>`; with no flag visible to this token, both.
    pub fn merge_methods(&self, url: &str) -> Result<Vec<&'static str>, String> {
        let text = self.must(&["api", &format!("repos/{}", repo_of(url))])?;
        let v: Value = serde_json::from_str(&text).map_err(|e| format!("gh gave bad JSON: {e}"))?;
        let flags = [
            ("merge", "allow_merge_commit"),
            ("squash", "allow_squash_merge"),
        ];
        if !flags.iter().any(|(_, f)| v.get(f).is_some()) {
            return Ok(vec!["merge", "squash"]);
        }
        Ok(flags
            .iter()
            .filter(|(_, f)| v.get(f).and_then(Value::as_bool).unwrap_or(false))
            .map(|(m, _)| *m)
            .collect())
    }

    /// `gh pr merge <url> --merge|--squash --match-head-commit <sha>`.
    pub fn merge(&self, url: &str, method: &str, sha: &str) -> Result<MergeOutcome, String> {
        if !matches!(method, "merge" | "squash") {
            return Ok(MergeOutcome::Refused(format!(
                "invalid merge method '{method}'"
            )));
        }
        let flag = format!("--{method}");
        // Never sent twice: a merge that went through but whose answer was lost would come
        // back refused. The caller blocks on a network error and a later retry sees it merged.
        let out = self.run_once(&["pr", "merge", url, &flag, "--match-head-commit", sha])?;
        let text = format!("{}{}", out.stdout, out.stderr).trim().to_string();
        Ok(if out.success() {
            MergeOutcome::Merged
        } else if head_moved().is_match(&text) {
            MergeOutcome::HeadMoved(text)
        } else {
            MergeOutcome::Refused(text)
        })
    }
}

#[cfg(test)]
#[path = "gh_pr_tests.rs"]
mod tests;
