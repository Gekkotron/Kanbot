//! `git`, as the autopilot uses it (docs/BEHAVIOR.md, A.4).

use std::path::Path;
use std::time::Duration;

use super::Cmd;
use super::cmd::CmdSpec;
use super::error_text::error_detail;

const GIT_TIMEOUT: Duration = Duration::from_secs(20);

fn git(cmd: &dyn Cmd, path: &str, dir: &Path, args: &[&str]) -> Result<String, String> {
    let spec = CmdSpec::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("PATH", path)
        .timeout(GIT_TIMEOUT);
    let out = cmd
        .run(&spec)
        .map_err(|e| format!("git not runnable ({e})"))?;
    if !out.success() {
        let err = error_detail(&out.stderr);
        return Err(format!("git {} failed: {err}", args.first().unwrap_or(&"")));
    }
    Ok(out.stdout.trim().to_string())
}

/// The repo's target branch: the part of `origin/HEAD` after the first `/`, else `main`.
pub fn target_branch(cmd: &dyn Cmd, path: &str, repo: &Path) -> String {
    git(
        cmd,
        path,
        repo,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    )
    .ok()
    .and_then(|r| r.split_once('/').map(|(_, b)| b.to_string()))
    .filter(|b| !b.is_empty())
    .unwrap_or_else(|| "main".to_string())
}

/// The branch checked out in a worktree: `rev-parse --abbrev-ref HEAD`.
pub fn current_branch(cmd: &dyn Cmd, path: &str, worktree: &Path) -> Result<String, String> {
    git(cmd, path, worktree, &["rev-parse", "--abbrev-ref", "HEAD"])
}

/// The commit checked out in a worktree: `rev-parse HEAD`.
pub fn head_commit(cmd: &dyn Cmd, path: &str, worktree: &Path) -> Result<String, String> {
    git(cmd, path, worktree, &["rev-parse", "HEAD"])
}

/// `git fetch --quiet <remote> <branch>`: updates `<remote>/<branch>`.
pub fn fetch(
    cmd: &dyn Cmd,
    path: &str,
    repo: &Path,
    remote: &str,
    branch: &str,
) -> Result<(), String> {
    git(cmd, path, repo, &["fetch", "--quiet", remote, branch]).map(|_| ())
}

/// The full sha `rev` names (`rev-parse --verify --quiet <rev>^{commit}`).
pub fn resolve(cmd: &dyn Cmd, path: &str, repo: &Path, rev: &str) -> Result<String, String> {
    let spec = format!("{rev}^{{commit}}");
    git(
        cmd,
        path,
        repo,
        &["rev-parse", "--verify", "--quiet", &spec],
    )
}

/// How many commits `to` has that `from` has not (`rev-list --count from..to`).
pub fn count_between(
    cmd: &dyn Cmd,
    path: &str,
    repo: &Path,
    from: &str,
    to: &str,
) -> Result<i64, String> {
    let range = format!("{from}..{to}");
    let out = git(cmd, path, repo, &["rev-list", "--count", &range])?;
    out.parse()
        .map_err(|_| format!("git rev-list gave no count: {out}"))
}

/// How many files have uncommitted changes in a worktree, untracked ones included
/// (`status --porcelain`, one line per file).
pub fn uncommitted(cmd: &dyn Cmd, path: &str, worktree: &Path) -> Result<i64, String> {
    let out = git(cmd, path, worktree, &["status", "--porcelain"])?;
    Ok(out.lines().filter(|l| !l.trim().is_empty()).count() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::FakeCmd;
    use crate::ext::cmd::CmdOutput;

    #[test]
    fn target_branch_is_origin_head_without_the_remote() {
        let fake = FakeCmd::new();
        fake.once("git -C /r symbolic-ref", CmdOutput::ok("origin/develop\n"));
        fake.once("git -C /r symbolic-ref", CmdOutput::fail(128, "no ref"));
        fake.once("git -C /r symbolic-ref", CmdOutput::ok("origin"));
        assert_eq!(target_branch(&fake, "/bin", Path::new("/r")), "develop");
        assert_eq!(target_branch(&fake, "/bin", Path::new("/r")), "main");
        assert_eq!(target_branch(&fake, "/bin", Path::new("/r")), "main");
        assert_eq!(
            fake.calls()[0],
            "git -C /r symbolic-ref --short refs/remotes/origin/HEAD"
        );
    }

    #[test]
    fn head_commit_is_trimmed() {
        let fake = FakeCmd::new();
        fake.once("git -C /wt rev-parse HEAD", CmdOutput::ok("abc123\n"));
        assert_eq!(
            head_commit(&fake, "/bin", Path::new("/wt")).unwrap(),
            "abc123"
        );
    }

    #[test]
    fn current_branch_is_trimmed_and_errors_are_text() {
        let fake = FakeCmd::new();
        fake.once(
            "git -C /wt rev-parse --abbrev-ref HEAD",
            CmdOutput::ok("feat/x\n"),
        );
        assert_eq!(
            current_branch(&fake, "/bin", Path::new("/wt")).unwrap(),
            "feat/x"
        );
        assert!(
            current_branch(&fake, "/bin", Path::new("/wt"))
                .unwrap_err()
                .starts_with("git not runnable")
        );
    }

    #[test]
    fn fetch_names_the_remote_and_branch() {
        let fake = FakeCmd::new();
        fake.once("git -C /r fetch", CmdOutput::ok(""));
        fake.once(
            "git -C /r fetch",
            CmdOutput::fail(128, "could not resolve host"),
        );
        assert_eq!(
            fetch(&fake, "/bin", Path::new("/r"), "origin", "main"),
            Ok(())
        );
        let err = fetch(&fake, "/bin", Path::new("/r"), "origin", "main").unwrap_err();
        assert_eq!(err, "git fetch failed: could not resolve host");
        assert_eq!(fake.calls()[0], "git -C /r fetch --quiet origin main");
    }

    #[test]
    fn a_failed_git_call_reports_the_fatal_line_not_the_progress() {
        use crate::ext::error_text::T672_STDERR;
        let fake = FakeCmd::new();
        fake.once("git -C /r fetch", CmdOutput::fail(128, T672_STDERR));
        let err = fetch(&fake, "/bin", Path::new("/r"), "origin", "main").unwrap_err();
        assert!(err.starts_with("git fetch failed: "), "{err}");
        assert!(
            err.contains("git-lfs filter-process: git-lfs: command not found"),
            "{err}"
        );
        assert!(err.contains("fatal: could not smudge"), "{err}");
        assert!(
            !err.contains('\r') && !err.contains("Updating files"),
            "{err}"
        );
    }

    #[test]
    fn resolve_asks_for_a_commit() {
        let fake = FakeCmd::new();
        fake.once("git -C /r rev-parse", CmdOutput::ok("abc\n"));
        assert_eq!(
            resolve(&fake, "/bin", Path::new("/r"), "origin/main").unwrap(),
            "abc"
        );
        assert_eq!(
            fake.calls()[0],
            "git -C /r rev-parse --verify --quiet origin/main^{commit}"
        );
    }

    #[test]
    fn count_between_parses_the_count() {
        let fake = FakeCmd::new();
        fake.once("git -C /r rev-list", CmdOutput::ok("30\n"));
        fake.once("git -C /r rev-list", CmdOutput::ok("many"));
        assert_eq!(
            count_between(&fake, "/bin", Path::new("/r"), "abc", "origin/main"),
            Ok(30)
        );
        assert_eq!(
            fake.calls()[0],
            "git -C /r rev-list --count abc..origin/main"
        );
        assert_eq!(
            count_between(&fake, "/bin", Path::new("/r"), "abc", "origin/main"),
            Err("git rev-list gave no count: many".into())
        );
    }

    #[test]
    fn uncommitted_counts_the_changed_files() {
        let fake = FakeCmd::new();
        fake.once("git -C /wt status", CmdOutput::ok(""));
        fake.once(
            "git -C /wt status",
            CmdOutput::ok(" M src/a.rs\n?? new.txt\n"),
        );
        fake.once(
            "git -C /wt status",
            CmdOutput::fail(128, "not a git repository"),
        );
        assert_eq!(uncommitted(&fake, "/bin", Path::new("/wt")), Ok(0));
        assert_eq!(uncommitted(&fake, "/bin", Path::new("/wt")), Ok(2));
        assert_eq!(
            uncommitted(&fake, "/bin", Path::new("/wt")),
            Err("git status failed: not a git repository".into())
        );
        assert_eq!(fake.calls()[0], "git -C /wt status --porcelain");
    }
}
