//! `git` as the review runner uses it (docs/BEHAVIOR.md, A.2.3 and A.4): a detached
//! worktree of the PR branch in the run dir, its head, push and refresh. Every call carries
//! the review's git identity and a `PATH` that finds node and the package managers; only the
//! calls that reach `origin` (fetch, push) also carry the GitHub token, with the config
//! that could run a repo-chosen program pinned (hooks, credential helpers, transports).

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use super::Cmd;
use super::cmd::{CmdOutput, CmdSpec};
use super::plain::{NO_COLOR_ENV, head};
use super::remote_tools::{RemoteTools, RunnerEnv};

const GIT_TIMEOUT: Duration = Duration::from_secs(300);
const ERROR_CHARS: usize = 300;

/// Config pinned on every call that carries the token (fetch, push). The PR's lifecycle
/// scripts and the fixer run unsandboxed and can write the repo's `.git/config`; anything
/// it makes git run would run with `GH_TOKEN` in its environment. Command-line config is
/// read last, so each entry wins over the repo's value:
/// - no repo hook (`reference-transaction`, `pre-auto-gc`, `pre-push`);
/// - the empty `credential.helper` drops every helper read before it (the repo's, the
///   URL-scoped ones, the user's), so gh's helper is the only one asked for the password
///   and the only one told it on `store`;
/// - `core.askPass` and `core.sshCommand` (between these entries, see [`ReviewGit::remote_env`])
///   are pinned to the user's own [`RemoteTools`], not the repo's;
/// - no transport that runs a local program the repo's config picks: `ext::<cmd>`, a local
///   path's `remote.<name>.uploadpack`/`receivepack` (multi-valued with the repo's value
///   first, so not pinnable), `git://`'s `core.gitProxy`. The review's origin is GitHub over
///   HTTPS or SSH. `GIT_ALLOW_PROTOCOL` in the runner's own environment still wins (memcheck
///   sets it for its local-path origin);
/// - no other local program a fetch runs: `core.fsmonitor` (the fetch reads the index for
///   its submodule check), `core.alternateRefsCommand` (once `objects/info/alternates` is
///   written; `true` lists no alternate refs), no submodule fetch at all, and no
///   auto-maintenance after it (`maintenance.auto`): its `gc --auto` can repack with
///   `--cruft`, which runs every `gc.recentObjectsHook`, a multi-valued key that cannot be
///   pinned.
const REMOTE_CONFIG_HEAD: [(&str, &str); 3] = [
    ("core.hooksPath", "/dev/null"),
    ("credential.helper", ""),
    ("credential.helper", "!gh auth git-credential"),
];
const REMOTE_CONFIG_TAIL: [(&str, &str); 7] = [
    ("protocol.ext.allow", "never"),
    ("protocol.file.allow", "never"),
    ("protocol.git.allow", "never"),
    ("core.fsmonitor", "false"),
    ("core.alternateRefsCommand", "true"),
    ("fetch.recurseSubmodules", "false"),
    ("maintenance.auto", "false"),
];

/// The refspec that mirrors a remote branch into `refs/remotes/origin`.
fn refspec(head: &str) -> String {
    format!("+refs/heads/{head}:refs/remotes/origin/{head}")
}

/// `owner/repo` of a GitHub remote URL: `https://github.com/o/r(.git)`, `ssh://git@github.com/o/r`
/// or scp-style `git@github.com:o/r.git`, where an SSH host alias such as `github.com-work`
/// counts as GitHub. `None` for anything else.
pub fn github_repo(remote: &str) -> Option<String> {
    let s = remote.trim().trim_end_matches('/');
    let s = s.strip_suffix(".git").unwrap_or(s);
    let (host, path) = match s.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?,
        None => s.split_once(':')?,
    };
    let host = host.rsplit('@').next().unwrap_or(host);
    let tail = host.strip_prefix("github.com")?;
    if !(tail.is_empty() || tail.starts_with(['-', ':'])) {
        return None;
    }
    match path.split('/').collect::<Vec<_>>().as_slice() {
        [owner, repo] if !owner.is_empty() && !repo.is_empty() => Some(format!("{owner}/{repo}")),
        _ => None,
    }
}

/// A diff without what moves when only the base changes: `index` lines and hunk positions.
fn comparable(diff: &str) -> String {
    diff.lines()
        .filter(|l| !l.starts_with("index "))
        .map(|l| if l.starts_with("@@") { "@@" } else { l })
        .collect::<Vec<_>>()
        .join("\n")
}

fn combined(out: &CmdOutput) -> String {
    format!("{}{}", out.stdout, out.stderr)
}

/// The output of a git call that ran `args`, or its error.
fn checked(args: &[&str], (ok, text): (bool, String)) -> Result<String, String> {
    if ok {
        return Ok(text);
    }
    Err(format!(
        "git {} failed: {}",
        args.first().unwrap_or(&""),
        head(&text, ERROR_CHARS)
    ))
}

/// `git` over a [`Cmd`]. `env` is set on every call (identity, `PATH`); `token` only on
/// fetch and push.
pub struct ReviewGit<'a> {
    cmd: &'a dyn Cmd,
    run_dir: PathBuf,
    env: Vec<(String, String)>,
    token: Option<String>,
    /// `None`: plain `ssh`, no prompt and no inherited command-line config.
    runner: Option<RunnerEnv>,
    tools: OnceLock<RemoteTools>,
}

impl<'a> ReviewGit<'a> {
    pub fn new(cmd: &'a dyn Cmd, run_dir: &Path, env: Vec<(String, String)>) -> Self {
        ReviewGit {
            cmd,
            run_dir: run_dir.to_path_buf(),
            env,
            token: None,
            runner: None,
            tools: OnceLock::new(),
        }
    }

    /// Authenticate fetch and push as the review's GitHub user: they get `GH_TOKEN`, which
    /// gh's credential helper (`gh auth git-credential`) answers with, so an HTTPS `origin`
    /// is reached as that user and not as gh's active account. No other call gets it: the
    /// dependency install, [`Self::exec`] and local git commands run without it.
    pub fn with_token(mut self, token: &str) -> Self {
        self.token = Some(token.to_string()).filter(|t| !t.is_empty());
        self
    }

    /// Pin the user's own SSH command and password prompt on fetch and push instead of plain
    /// `ssh` and none, never the repo's: [`RemoteTools::resolve`], run once in the dir of the
    /// first call that reaches `origin` (the checkout's fetch, in the project's repo). Keep
    /// `env`'s own command-line config on those calls too.
    pub fn with_runner_env(mut self, env: RunnerEnv) -> Self {
        self.runner = Some(env);
        self
    }

    /// The env of a call that reaches `origin` from `dir`: the token, and
    /// [`REMOTE_CONFIG_HEAD`], the user's [`RemoteTools`] and [`REMOTE_CONFIG_TAIL`] as
    /// command-line config after the runner's own ([`RunnerEnv::config_env`]); git reads it
    /// after the repo's config and passes it on to its own child processes.
    fn remote_env(&self, dir: &Path) -> Vec<(String, String)> {
        let tools = self.tools.get_or_init(|| match &self.runner {
            Some(env) => RemoteTools::resolve(self.cmd, dir, env),
            None => RemoteTools::default(),
        });
        let pinned: Vec<(&str, &str)> = REMOTE_CONFIG_HEAD
            .into_iter()
            .chain([
                ("core.askPass", tools.ask_pass.as_str()),
                ("core.sshCommand", tools.ssh_command.as_str()),
            ])
            .chain(REMOTE_CONFIG_TAIL)
            .collect();
        let mut env = match &self.runner {
            Some(r) => r.config_env(&pinned),
            None => RunnerEnv::default().config_env(&pinned),
        };
        env.extend(self.token.clone().map(|t| ("GH_TOKEN".into(), t)));
        env
    }

    /// Run any program with the review's environment and colour off, in `cwd`.
    pub fn exec<I, S>(
        &self,
        program: &str,
        args: I,
        cwd: &Path,
        timeout: Duration,
    ) -> io::Result<CmdOutput>
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        let mut spec = CmdSpec::new(program).args(args).cwd(cwd).timeout(timeout);
        for (k, v) in &self.env {
            spec = spec.env(k, v);
        }
        for (k, v) in NO_COLOR_ENV {
            spec = spec.env(k, v);
        }
        self.cmd.run(&spec)
    }

    /// `git -C <dir> <args>`: success flag and stdout+stderr.
    fn git(&self, dir: &Path, args: &[&str]) -> (bool, String) {
        self.git_with(dir, args, &[])
    }

    /// [`Self::git`] with `extra` set on top of the review's environment.
    fn git_with(&self, dir: &Path, args: &[&str], extra: &[(String, String)]) -> (bool, String) {
        let mut spec = CmdSpec::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .timeout(GIT_TIMEOUT);
        for (k, v) in &self.env {
            spec = spec.env(k, v);
        }
        for (k, v) in extra {
            spec = spec.env(k, v);
        }
        match self.cmd.run(&spec) {
            Ok(out) => (out.success(), combined(&out)),
            Err(e) => (false, format!("git not runnable ({e})")),
        }
    }

    fn must(&self, dir: &Path, args: &[&str]) -> Result<String, String> {
        checked(args, self.git(dir, args))
    }

    /// `git fetch origin <refspec of branch>`, authenticated (see [`Self::with_token`]).
    fn fetch(&self, dir: &Path, branch: &str) -> Result<(), String> {
        let args = ["fetch", "origin", &refspec(branch)];
        checked(&args, self.git_with(dir, &args, &self.remote_env(dir))).map(drop)
    }

    /// The GitHub `owner/repo` of the repo's `origin` remote; `None` when it cannot be read
    /// or is not on GitHub.
    pub fn origin_repo(&self, repo: &Path) -> Option<String> {
        let (ok, text) = self.git(repo, &["remote", "get-url", "origin"]);
        if !ok {
            return None;
        }
        github_repo(text.lines().next().unwrap_or(""))
    }

    /// Fetch the PR branch into the repo and add a detached worktree of it under the run
    /// dir. The worktree path is returned.
    pub fn checkout(&self, repo: &Path, head: &str) -> Result<PathBuf, String> {
        let wt = self.run_dir.join("wt");
        self.fetch(repo, head)?;
        let wt_arg = wt.to_string_lossy().into_owned();
        self.must(
            repo,
            &[
                "worktree",
                "add",
                "--detach",
                &wt_arg,
                &format!("origin/{head}"),
            ],
        )?;
        Ok(wt)
    }

    /// `git rev-parse HEAD`.
    pub fn head_sha(&self, wt: &Path) -> Result<String, String> {
        Ok(self.must(wt, &["rev-parse", "HEAD"])?.trim().to_string())
    }

    /// Subjects of the first-parent commits made since `since`.
    pub fn subjects(&self, wt: &Path, since: &str) -> Result<Vec<String>, String> {
        let range = format!("{since}..HEAD");
        let out = self.must(wt, &["log", "--first-parent", "--format=%s", &range])?;
        Ok(out
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(String::from)
            .collect())
    }

    /// `git push --no-verify origin HEAD:<head>` with colour off: success and the trimmed
    /// output. No repo hook or credential helper runs (see [`REMOTE_CONFIG_HEAD`]; `--no-verify`
    /// says so for `pre-push` too). CI runs the same checks on the pushed commit.
    pub fn push(&self, wt: &Path, head: &str) -> (bool, String) {
        let refspec = format!("HEAD:{head}");
        let mut extra: Vec<(String, String)> = NO_COLOR_ENV
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        extra.extend(self.remote_env(wt));
        let (ok, text) = self.git_with(wt, &["push", "--no-verify", "origin", &refspec], &extra);
        (ok, text.trim().to_string())
    }

    /// Bring the checkout to the remote branch: fetch, then a detached checkout.
    pub fn refresh(&self, wt: &Path, head: &str) -> Result<(), String> {
        self.fetch(wt, head)?;
        self.must(wt, &["checkout", "--detach", &format!("origin/{head}")])?;
        Ok(())
    }

    /// The PR's own changes, `git diff origin/<base>...HEAD` after fetching the base, without
    /// line numbers or blob ids: merging a base that left them alone gives the same text.
    pub fn pr_diff(&self, wt: &Path, base: &str) -> Result<String, String> {
        self.fetch(wt, base)?;
        let range = format!("origin/{base}...HEAD");
        let out = self.must(wt, &["diff", "--no-color", "--no-ext-diff", &range])?;
        Ok(comparable(&out))
    }

    /// The PR's diff for a reviewer that cannot run `gh`: `git diff origin/<base>...HEAD`
    /// after fetching the base, hunks kept.
    pub fn review_diff(&self, wt: &Path, base: &str) -> Result<String, String> {
        self.fetch(wt, base)?;
        let range = format!("origin/{base}...HEAD");
        self.must(wt, &["diff", "--no-color", "--no-ext-diff", &range])
    }

    /// The diff of a fix for a re-review by a reviewer that cannot run git itself:
    /// `git diff <old>..<new>`, hunks kept. Both commits are in the checkout already.
    pub fn fix_diff(&self, wt: &Path, old: &str, new: &str) -> Result<String, String> {
        let range = format!("{old}..{new}");
        self.must(wt, &["diff", "--no-color", "--no-ext-diff", &range])
    }

    /// Start merging `origin/<base>` into the checkout for a fixer that cannot run git (its
    /// sandbox cannot write the worktree's git dir): fetch the base, then `git merge`. A
    /// conflicting merge stays in progress with its conflicts in the working tree, for the
    /// agent to resolve and [`Self::commit_all`] to conclude; a clean one is committed here.
    /// A merge that could not even start is an error.
    pub fn start_merge(&self, wt: &Path, base: &str) -> Result<(), String> {
        self.fetch(wt, base)?;
        let theirs = format!("origin/{base}");
        let (ok, text) = self.git(wt, &["merge", "--no-edit", &theirs]);
        if ok || self.merging(wt) {
            return Ok(());
        }
        Err(format!("git merge failed: {}", head(&text, ERROR_CHARS)))
    }

    /// True while a merge is in progress (`MERGE_HEAD` exists).
    fn merging(&self, wt: &Path) -> bool {
        self.git(wt, &["rev-parse", "-q", "--verify", "MERGE_HEAD"])
            .0
    }

    /// Commit whatever the agent left in the working tree: `git add -A`, then a commit when
    /// `git status --porcelain` shows anything or a merge is in progress (conflicts resolved
    /// to the current tree still conclude it). True when it committed. An unmerged file that
    /// still holds conflict markers is an error before anything is staged: `add -A` would
    /// mark it resolved, markers and all.
    pub fn commit_all(&self, wt: &Path, message: &str) -> Result<bool, String> {
        self.check_conflicts_resolved(wt)?;
        self.must(wt, &["add", "-A"])?;
        if self.must(wt, &["status", "--porcelain"])?.trim().is_empty() && !self.merging(wt) {
            return Ok(false);
        }
        self.must(wt, &["commit", "-m", message])?;
        Ok(true)
    }

    /// The unmerged paths (`git diff --diff-filter=U`) are all still unmerged after a fixer
    /// that cannot run git, resolved or not; `git diff --check` on them tells the resolved
    /// ones apart by their leftover conflict markers. Its whitespace errors are ignored.
    fn check_conflicts_resolved(&self, wt: &Path) -> Result<(), String> {
        let listed = self.must(wt, &["diff", "--name-only", "--diff-filter=U"])?;
        let unmerged: Vec<&str> = listed.lines().filter(|l| !l.trim().is_empty()).collect();
        if unmerged.is_empty() {
            return Ok(());
        }
        let mut args = vec!["diff", "--no-color", "--check", "--"];
        args.extend(&unmerged);
        let (_, text) = self.git(wt, &args);
        let mut left: Vec<&str> = text
            .lines()
            .filter_map(|l| l.strip_suffix(": leftover conflict marker"))
            .filter_map(|l| l.rsplit_once(':').map(|(path, _line)| path))
            .collect();
        left.dedup();
        if left.is_empty() {
            return Ok(());
        }
        Err(format!(
            "unresolved merge conflicts left in: {}",
            head(&left.join(", "), ERROR_CHARS)
        ))
    }

    /// Remove the worktree and prune. A failure is logged with git's message: the checkout
    /// stays registered until the next sweep of the runs dir tries again (T-750).
    pub fn remove(&self, repo: &Path, wt: &Path) {
        if let Err(e) = self.try_remove(repo, wt) {
            tracing::warn!("review checkout {} not removed: {e}", wt.display());
        }
    }

    /// `git worktree remove --force` then `prune`, both always run: the first failure's git
    /// message, else `Ok`.
    pub fn try_remove(&self, repo: &Path, wt: &Path) -> Result<(), String> {
        let wt_arg = wt.to_string_lossy().into_owned();
        let removed = checked(
            &["worktree", "remove"],
            self.git(repo, &["worktree", "remove", "--force", &wt_arg]),
        );
        let pruned = checked(
            &["worktree", "prune"],
            self.git(repo, &["worktree", "prune"]),
        );
        removed.and(pruned).map(drop)
    }
}

#[cfg(test)]
#[path = "checkout_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "checkout_remote_tests.rs"]
mod remote_tests;
