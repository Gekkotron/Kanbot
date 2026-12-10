//! `git` as the review runner uses it (docs/BEHAVIOR.md, A.2.3 and A.4): a detached
//! worktree of the PR branch in the run dir, its head, push and refresh. Every call carries
//! the review's git identity and a `PATH` that finds node and the package managers.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::Cmd;
use super::cmd::{CmdOutput, CmdSpec};
use super::plain::{NO_COLOR_ENV, head};

const GIT_TIMEOUT: Duration = Duration::from_secs(300);
const ERROR_CHARS: usize = 300;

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

/// `git` over a [`Cmd`]. `env` is set on every call (identity, `PATH`).
pub struct ReviewGit<'a> {
    cmd: &'a dyn Cmd,
    run_dir: PathBuf,
    env: Vec<(String, String)>,
}

impl<'a> ReviewGit<'a> {
    pub fn new(cmd: &'a dyn Cmd, run_dir: &Path, env: Vec<(String, String)>) -> Self {
        ReviewGit {
            cmd,
            run_dir: run_dir.to_path_buf(),
            env,
        }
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
    fn git_with(&self, dir: &Path, args: &[&str], extra: &[(&str, &str)]) -> (bool, String) {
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
        let (ok, text) = self.git(dir, args);
        if ok {
            return Ok(text);
        }
        Err(format!(
            "git {} failed: {}",
            args.first().unwrap_or(&""),
            head(&text, ERROR_CHARS)
        ))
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
        self.must(repo, &["fetch", "origin", &refspec(head)])?;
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

    /// `git push origin HEAD:<head>` with colour off (its pre-push hook prints the output
    /// a failure quotes): success and the trimmed output.
    pub fn push(&self, wt: &Path, head: &str) -> (bool, String) {
        let refspec = format!("HEAD:{head}");
        let (ok, text) = self.git_with(wt, &["push", "origin", &refspec], &NO_COLOR_ENV);
        (ok, text.trim().to_string())
    }

    /// Bring the checkout to the remote branch: fetch, then a detached checkout.
    pub fn refresh(&self, wt: &Path, head: &str) -> Result<(), String> {
        self.must(wt, &["fetch", "origin", &refspec(head)])?;
        self.must(wt, &["checkout", "--detach", &format!("origin/{head}")])?;
        Ok(())
    }

    /// The PR's own changes, `git diff origin/<base>...HEAD` after fetching the base, without
    /// line numbers or blob ids: merging a base that left them alone gives the same text.
    pub fn pr_diff(&self, wt: &Path, base: &str) -> Result<String, String> {
        self.must(wt, &["fetch", "origin", &refspec(base)])?;
        let range = format!("origin/{base}...HEAD");
        let out = self.must(wt, &["diff", "--no-color", "--no-ext-diff", &range])?;
        Ok(comparable(&out))
    }

    /// The PR's diff for a reviewer that cannot run `gh`: `git diff origin/<base>...HEAD`
    /// after fetching the base, hunks kept.
    pub fn review_diff(&self, wt: &Path, base: &str) -> Result<String, String> {
        self.must(wt, &["fetch", "origin", &refspec(base)])?;
        let range = format!("origin/{base}...HEAD");
        self.must(wt, &["diff", "--no-color", "--no-ext-diff", &range])
    }

    /// Commit whatever the agent left in the working tree: `git add -A`, then a commit when
    /// `git status --porcelain` shows anything. True when it committed.
    pub fn commit_all(&self, wt: &Path, message: &str) -> Result<bool, String> {
        self.must(wt, &["add", "-A"])?;
        if self.must(wt, &["status", "--porcelain"])?.trim().is_empty() {
            return Ok(false);
        }
        self.must(wt, &["commit", "-m", message])?;
        Ok(true)
    }

    /// Remove the worktree and prune; best effort.
    pub fn remove(&self, repo: &Path, wt: &Path) {
        let wt_arg = wt.to_string_lossy().into_owned();
        self.git(repo, &["worktree", "remove", "--force", &wt_arg]);
        self.git(repo, &["worktree", "prune"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::FakeCmd;

    fn git<'a>(fake: &'a FakeCmd) -> ReviewGit<'a> {
        ReviewGit::new(
            fake,
            Path::new("/runs/T-1/review-x"),
            vec![("GIT_AUTHOR_NAME".into(), "Bot".into())],
        )
    }

    #[test]
    fn checkout_fetches_then_adds_a_detached_worktree() {
        let fake = FakeCmd::new();
        fake.on("git -C /repo", CmdOutput::ok(""));
        let wt = git(&fake).checkout(Path::new("/repo"), "feat/x").unwrap();
        assert_eq!(wt, Path::new("/runs/T-1/review-x/wt"));
        assert_eq!(
            fake.calls(),
            [
                "git -C /repo fetch origin +refs/heads/feat/x:refs/remotes/origin/feat/x",
                "git -C /repo worktree add --detach /runs/T-1/review-x/wt origin/feat/x",
            ]
        );
        assert!(
            fake.specs()[0]
                .env
                .iter()
                .any(|(k, _)| k == "GIT_AUTHOR_NAME")
        );
    }

    #[test]
    fn github_remotes_give_their_owner_and_repo() {
        for (remote, want) in [
            ("https://github.com/o/r.git", Some("o/r")),
            ("https://github.com/o/r", Some("o/r")),
            ("https://github.com/o/r/\n", Some("o/r")),
            ("https://user@github.com/o/r.git", Some("o/r")),
            ("git@github.com:o/r.git", Some("o/r")),
            ("git@github.com-alias:O/R.git", Some("O/R")),
            ("ssh://git@github.com/o/r.git", Some("o/r")),
            ("ssh://git@github.com:22/o/r", Some("o/r")),
            ("https://gitlab.com/o/r.git", None),
            ("git@example.com:o/r.git", None),
            ("https://github.company.dev/o/r", None),
            ("https://github.com/o", None),
            ("https://github.com/o/r/x", None),
            ("/srv/git/r.git", None),
            ("", None),
        ] {
            assert_eq!(github_repo(remote).as_deref(), want, "{remote}");
        }
    }

    #[test]
    fn origin_repo_reads_the_origin_remote() {
        let fake = FakeCmd::new();
        fake.once(
            "git -C /repo remote get-url origin",
            CmdOutput::ok("git@github.com:o/r.git\n"),
        );
        fake.once("git -C /other", CmdOutput::fail(2, "no such remote"));
        let g = git(&fake);
        assert_eq!(g.origin_repo(Path::new("/repo")).as_deref(), Some("o/r"));
        assert_eq!(g.origin_repo(Path::new("/other")), None);
    }

    #[test]
    fn pr_diff_fetches_the_base_and_drops_what_a_base_merge_moves() {
        let fake = FakeCmd::new();
        fake.once(
            "git -C /wt diff",
            CmdOutput::ok("diff --git a/x b/x\nindex 1..2 100644\n@@ -3,2 +9,3 @@ fn f()\n+new\n"),
        );
        fake.on("git -C /wt fetch", CmdOutput::ok(""));
        let diff = git(&fake).pr_diff(Path::new("/wt"), "main").unwrap();
        assert_eq!(diff, "diff --git a/x b/x\n@@\n+new");
        assert_eq!(
            fake.calls(),
            [
                "git -C /wt fetch origin +refs/heads/main:refs/remotes/origin/main",
                "git -C /wt diff --no-color --no-ext-diff origin/main...HEAD",
            ]
        );
    }

    #[test]
    fn review_diff_keeps_the_hunks() {
        let fake = FakeCmd::new();
        fake.once(
            "git -C /wt diff",
            CmdOutput::ok("diff --git a/x b/x\nindex 1..2 100644\n@@ -3,2 +9,3 @@\n+new\n"),
        );
        fake.on("git -C /wt fetch", CmdOutput::ok(""));
        let diff = git(&fake).review_diff(Path::new("/wt"), "main").unwrap();
        assert!(diff.contains("@@ -3,2 +9,3 @@") && diff.contains("index 1..2"));
    }

    #[test]
    fn commit_all_commits_only_when_something_changed() {
        let fake = FakeCmd::new();
        fake.once("git -C /wt status", CmdOutput::ok(" M a.rs\n"));
        fake.once("git -C /wt status", CmdOutput::ok(""));
        fake.on("git -C", CmdOutput::ok(""));
        let g = git(&fake);
        assert!(g.commit_all(Path::new("/wt"), "msg").unwrap());
        assert!(!g.commit_all(Path::new("/wt"), "msg").unwrap());
        assert_eq!(
            fake.calls(),
            [
                "git -C /wt add -A",
                "git -C /wt status --porcelain",
                "git -C /wt commit -m msg",
                "git -C /wt add -A",
                "git -C /wt status --porcelain",
            ]
        );
    }

    #[test]
    fn a_failed_fetch_names_the_subcommand() {
        let fake = FakeCmd::new();
        fake.on("git -C /repo", CmdOutput::fail(128, "no such remote"));
        let err = git(&fake).checkout(Path::new("/repo"), "b").unwrap_err();
        assert_eq!(err, "git fetch failed: no such remote");
    }

    #[test]
    fn a_failed_git_call_quotes_plain_text() {
        let fake = FakeCmd::new();
        fake.on(
            "git -C /repo",
            CmdOutput::fail(
                128,
                "\u{1b}[31mfatal:\u{1b}[0m couldn't find remote ref b\n",
            ),
        );
        let err = git(&fake).checkout(Path::new("/repo"), "b").unwrap_err();
        assert_eq!(err, "git fetch failed: fatal: couldn't find remote ref b");
    }

    #[test]
    fn head_subjects_push_refresh_and_remove() {
        let fake = FakeCmd::new();
        fake.once("git -C /wt rev-parse HEAD", CmdOutput::ok("abc123\n"));
        fake.once("git -C /wt log", CmdOutput::ok("one\n\ntwo\n"));
        fake.once("git -C /wt push", CmdOutput::fail(1, " ! [rejected] x\n"));
        fake.on("git -C", CmdOutput::ok(""));
        let g = git(&fake);
        assert_eq!(g.head_sha(Path::new("/wt")).unwrap(), "abc123");
        assert_eq!(g.subjects(Path::new("/wt"), "old").unwrap(), ["one", "two"]);
        let (ok, text) = g.push(Path::new("/wt"), "feat/x");
        assert!(!ok && text == "! [rejected] x");
        g.refresh(Path::new("/wt"), "feat/x").unwrap();
        g.remove(Path::new("/repo"), Path::new("/wt"));
        let calls = fake.calls();
        assert!(calls.contains(&"git -C /wt log --first-parent --format=%s old..HEAD".to_string()));
        assert!(calls.contains(&"git -C /wt push origin HEAD:feat/x".to_string()));
        assert!(calls.contains(&"git -C /wt checkout --detach origin/feat/x".to_string()));
        assert!(calls.contains(&"git -C /repo worktree remove --force /wt".to_string()));
        assert_eq!(calls.last().unwrap(), "git -C /repo worktree prune");
    }
}
