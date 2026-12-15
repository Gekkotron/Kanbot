//! `gh`, the GitHub command line, as the autopilot uses it (docs/BEHAVIOR.md, A.4).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use super::Cmd;
use super::cmd::CmdSpec;

pub const GH_TIMEOUT: Duration = Duration::from_secs(20);

/// A pull request as `gh pr view` reports it for the sync.
#[derive(Debug, Clone, PartialEq)]
pub struct PrView {
    pub number: Option<i64>,
    pub checks: Vec<Value>,
}

/// A pull request's head commit and whether it merges cleanly, for the review sweep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrHead {
    pub oid: String,
    /// `MERGEABLE`, `CONFLICTING` or `UNKNOWN` (GitHub computes it lazily).
    pub mergeable: String,
    /// The base branch's name; empty when GitHub does not say.
    pub base: String,
}

/// Each account's token, by login (`""` for no account), shared by a [`Gh`] and its
/// [`Gh::as_user`] copies.
type Tokens = Arc<Mutex<HashMap<String, String>>>;

/// `gh` run through a [`Cmd`]. The token of `gh auth token --user <user>` is read on the
/// first call and kept for the life of this value (one sync pass), per account: the copies
/// [`Gh::as_user`] makes share it, so a pass reads each project's account once.
pub struct Gh<'a> {
    pub(super) cmd: &'a dyn Cmd,
    pub(super) path: String,
    pub(super) user: Option<String>,
    pub(super) tokens: Tokens,
    /// The pauses before each retry of a review call that failed with a network error;
    /// none by default (the board's sweeps run again in a minute anyway).
    pub(super) net_pauses: Vec<Duration>,
}

impl<'a> Gh<'a> {
    /// `path` is the `PATH` the command gets; `user` the account to push and read as.
    pub fn new(cmd: &'a dyn Cmd, path: String, user: Option<String>) -> Self {
        Gh {
            cmd,
            path,
            user,
            tokens: Tokens::default(),
            net_pauses: Vec::new(),
        }
    }

    /// This `gh` acting as `user` (a project's account, docs/BEHAVIOR.md B.1.9), sharing
    /// the token cache: `None` keeps the current account.
    pub fn as_user(&self, user: Option<&str>) -> Gh<'a> {
        Gh {
            cmd: self.cmd,
            path: self.path.clone(),
            user: user.map(String::from).or_else(|| self.user.clone()),
            tokens: Arc::clone(&self.tokens),
            net_pauses: self.net_pauses.clone(),
        }
    }

    /// The account this `gh` acts as.
    pub fn user(&self) -> Option<&str> {
        self.user.as_deref()
    }

    fn key(&self) -> String {
        self.user.clone().unwrap_or_default()
    }

    /// The token cached for this account, if one was read (maybe empty: a refusal).
    pub(super) fn cached_token(&self) -> Option<String> {
        let tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        tokens.get(&self.key()).cloned()
    }

    pub(super) fn cache_token(&self, token: &str) {
        let mut tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        tokens.insert(self.key(), token.to_string());
    }

    /// Try a review call that failed with a network error again after each of these pauses
    /// (the review runner: [`NET_RETRY_PAUSES`](super::gh_net::NET_RETRY_PAUSES)).
    pub fn with_net_pauses(mut self, pauses: Vec<Duration>) -> Self {
        self.net_pauses = pauses;
        self
    }

    pub(super) fn base(&self) -> CmdSpec {
        CmdSpec::new("gh")
            .env("PATH", &self.path)
            .timeout(GH_TIMEOUT)
    }

    /// The token for `GH_TOKEN`: empty when there is no user or `gh` refuses.
    fn token(&self) -> String {
        if let Some(t) = self.cached_token() {
            return t;
        }
        let token = match &self.user {
            None => String::new(),
            Some(user) => {
                let spec = self.base().args(["auth", "token", "--user", user]);
                match self.cmd.run(&spec) {
                    Ok(out) if out.success() => out.stdout.trim().to_string(),
                    _ => String::new(),
                }
            }
        };
        self.cache_token(&token);
        token
    }

    /// The output of `gh <args>`, or an error with the start of its stderr.
    fn text(&self, args: &[&str], cwd: Option<&Path>) -> Result<String, String> {
        let mut spec = self.base().args(args);
        let token = self.token();
        if !token.is_empty() {
            spec = spec.env("GH_TOKEN", token);
        }
        if let Some(dir) = cwd {
            spec = spec.cwd(dir);
        }
        let out = self
            .cmd
            .run(&spec)
            .map_err(|e| format!("gh not runnable ({e})"))?;
        if !out.success() {
            let err: String = out.stderr.trim().chars().take(200).collect();
            return Err(format!(
                "gh {} failed: {err}",
                args[..2.min(args.len())].join(" ")
            ));
        }
        Ok(out.stdout)
    }

    fn json(&self, args: &[&str], cwd: Option<&Path>) -> Result<Value, String> {
        let out = self.text(args, cwd)?;
        let text = if out.trim().is_empty() { "null" } else { &out };
        serde_json::from_str(text).map_err(|e| format!("gh gave bad JSON: {e}"))
    }

    /// `gh pr view <url> --json number,state,statusCheckRollup`.
    pub fn pr_view(&self, url: &str) -> Result<Option<PrView>, String> {
        let v = self.json(
            &[
                "pr",
                "view",
                url,
                "--json",
                "number,state,statusCheckRollup",
            ],
            None,
        )?;
        if v.is_null() {
            return Ok(None);
        }
        Ok(Some(PrView {
            number: v.get("number").and_then(Value::as_i64),
            checks: v
                .get("statusCheckRollup")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        }))
    }

    /// `gh pr view <url> --json state`: `OPEN`, `MERGED` or `CLOSED`.
    pub fn pr_state(&self, url: &str) -> Result<Option<String>, String> {
        let v = self.json(&["pr", "view", url, "--json", "state"], None)?;
        Ok(v.get("state").and_then(Value::as_str).map(String::from))
    }

    /// `gh pr view <url> --json headRefOid`: the commit the PR's branch points at.
    pub fn pr_head_oid(&self, url: &str) -> Result<Option<String>, String> {
        let v = self.json(&["pr", "view", url, "--json", "headRefOid"], None)?;
        Ok(v.get("headRefOid")
            .and_then(Value::as_str)
            .map(String::from))
    }

    /// `gh pr view <url> --json headRefOid,mergeable,baseRefName`: the commit the PR's
    /// branch points at, its mergeability and its base branch; `None` without a head.
    pub fn pr_head(&self, url: &str) -> Result<Option<PrHead>, String> {
        let fields = "headRefOid,mergeable,baseRefName";
        let v = self.json(&["pr", "view", url, "--json", fields], None)?;
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let oid = text("headRefOid");
        Ok((!oid.is_empty()).then(|| PrHead {
            oid,
            mergeable: text("mergeable"),
            base: text("baseRefName"),
        }))
    }

    /// `gh api repos/<o/r>/git/ref/heads/<branch>`: the commit the branch `branch` of the
    /// PR's repository points at; `None` when GitHub gives none.
    pub fn branch_sha(&self, url: &str, branch: &str) -> Result<Option<String>, String> {
        let path = format!(
            "repos/{}/git/ref/heads/{branch}",
            super::gh_pr::repo_of(url)
        );
        let v = self.json(&["api", &path], None)?;
        Ok(v.pointer("/object/sha")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from))
    }

    /// `gh pr update-branch <url>`: merge the PR's base branch into its branch on GitHub
    /// (a merge commit, never a rebase).
    pub fn update_branch(&self, url: &str) -> Result<(), String> {
        self.text(&["pr", "update-branch", url], None).map(|_| ())
    }

    /// `gh pr list --head <branch> --json url --limit 1`, run in the worktree.
    pub fn pr_for_branch(&self, worktree: &Path, branch: &str) -> Result<Option<String>, String> {
        let v = self.json(
            &[
                "pr", "list", "--head", branch, "--json", "url", "--limit", "1",
            ],
            Some(worktree),
        )?;
        Ok(v.get(0)
            .and_then(|p| p.get("url"))
            .and_then(Value::as_str)
            .map(String::from))
    }
}

#[cfg(test)]
#[path = "gh_tokens_tests.rs"]
mod tokens_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::FakeCmd;
    use crate::ext::cmd::CmdOutput;

    fn gh<'a>(fake: &'a FakeCmd, user: Option<&str>) -> Gh<'a> {
        Gh::new(fake, "/bin".into(), user.map(String::from))
    }

    #[test]
    fn pr_view_reads_number_and_checks_with_a_cached_token() {
        let fake = FakeCmd::new();
        fake.once("gh auth token --user bot", CmdOutput::ok("tok\n"));
        fake.on(
            "gh pr view",
            CmdOutput::ok(
                r#"{"number":7,"state":"OPEN","statusCheckRollup":[{"conclusion":"SUCCESS"}]}"#,
            ),
        );
        let gh = gh(&fake, Some("bot"));
        let url = "https://github.com/o/r/pull/7";
        let v = gh.pr_view(url).unwrap().unwrap();
        assert_eq!((v.number, v.checks.len()), (Some(7), 1));
        gh.pr_view(url).unwrap();
        assert_eq!(
            fake.calls(),
            [
                "gh auth token --user bot".to_string(),
                format!("gh pr view {url} --json number,state,statusCheckRollup"),
                format!("gh pr view {url} --json number,state,statusCheckRollup"),
            ]
        );
        let env: Vec<_> = fake.specs()[1]
            .env
            .iter()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.to_string_lossy().into_owned(),
                )
            })
            .collect();
        assert!(env.contains(&("GH_TOKEN".into(), "tok".into())));
    }

    #[test]
    fn without_a_user_gh_uses_its_own_login() {
        let fake = FakeCmd::new();
        fake.on("gh pr view", CmdOutput::ok(r#"{"state":"MERGED"}"#));
        let gh = gh(&fake, None);
        assert_eq!(gh.pr_state("u").unwrap().as_deref(), Some("MERGED"));
        assert_eq!(fake.calls(), ["gh pr view u --json state"]);
        assert!(fake.specs()[0].env.iter().all(|(k, _)| k != "GH_TOKEN"));
    }

    #[test]
    fn pr_head_oid_reads_the_head_commit() {
        let fake = FakeCmd::new();
        fake.on("gh pr view", CmdOutput::ok(r#"{"headRefOid":"abc123"}"#));
        let gh = gh(&fake, None);
        assert_eq!(gh.pr_head_oid("u").unwrap().as_deref(), Some("abc123"));
        assert_eq!(fake.calls(), ["gh pr view u --json headRefOid"]);
    }

    #[test]
    fn pr_head_reads_the_head_commit_and_mergeability() {
        let fake = FakeCmd::new();
        fake.once(
            "gh pr view",
            CmdOutput::ok(
                r#"{"headRefOid":"abc123","mergeable":"CONFLICTING","baseRefName":"main"}"#,
            ),
        );
        fake.on("gh pr view", CmdOutput::ok(r#"{"headRefOid":""}"#));
        let gh = gh(&fake, None);
        let head = PrHead {
            oid: "abc123".into(),
            mergeable: "CONFLICTING".into(),
            base: "main".into(),
        };
        assert_eq!(gh.pr_head("u").unwrap(), Some(head));
        assert_eq!(gh.pr_head("u").unwrap(), None);
        assert_eq!(
            fake.calls()[0],
            "gh pr view u --json headRefOid,mergeable,baseRefName"
        );
    }

    #[test]
    fn branch_sha_reads_the_ref_of_the_prs_repository() {
        let fake = FakeCmd::new();
        fake.once(
            "gh api repos/o/r/git/ref/heads/main",
            CmdOutput::ok(r#"{"ref":"refs/heads/main","object":{"sha":"b1","type":"commit"}}"#),
        );
        fake.on("gh api", CmdOutput::fail(1, "HTTP 404: Not Found"));
        let gh = gh(&fake, None);
        let url = "https://github.com/o/r/pull/3";
        assert_eq!(gh.branch_sha(url, "main").unwrap().as_deref(), Some("b1"));
        assert!(gh.branch_sha(url, "main").unwrap_err().contains("404"));
    }

    #[test]
    fn update_branch_merges_the_base_on_github() {
        let fake = FakeCmd::new();
        fake.once(
            "gh pr update-branch",
            CmdOutput::ok("✓ PR branch updated\n"),
        );
        fake.on(
            "gh pr update-branch",
            CmdOutput::fail(1, "merge conflict between base and head"),
        );
        let gh = gh(&fake, None);
        gh.update_branch("u").unwrap();
        assert!(gh.update_branch("u").unwrap_err().contains("conflict"));
        assert_eq!(fake.calls()[0], "gh pr update-branch u");
    }

    #[test]
    fn branch_lookup_runs_in_the_worktree() {
        let fake = FakeCmd::new();
        fake.once("gh pr list", CmdOutput::ok("[]"));
        fake.on(
            "gh pr list",
            CmdOutput::ok(r#"[{"url":"https://github.com/o/r/pull/3"}]"#),
        );
        let gh = gh(&fake, None);
        assert_eq!(gh.pr_for_branch(Path::new("/wt"), "feat/x").unwrap(), None);
        assert_eq!(
            gh.pr_for_branch(Path::new("/wt"), "feat/x")
                .unwrap()
                .as_deref(),
            Some("https://github.com/o/r/pull/3")
        );
        assert_eq!(
            fake.calls()[0],
            "gh pr list --head feat/x --json url --limit 1"
        );
        assert_eq!(fake.specs()[0].cwd.as_deref(), Some(Path::new("/wt")));
    }

    #[test]
    fn failures_carry_the_command_and_stderr() {
        let fake = FakeCmd::new();
        fake.on("gh pr view", CmdOutput::fail(1, "no such pr"));
        let err = gh(&fake, None).pr_view("u").unwrap_err();
        assert_eq!(err, "gh pr view failed: no such pr");
        let fake = FakeCmd::new();
        assert!(
            gh(&fake, None)
                .pr_view("u")
                .unwrap_err()
                .starts_with("gh not runnable")
        );
    }
}
