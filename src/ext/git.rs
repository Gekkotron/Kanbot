//! `git`, as the autopilot uses it (docs/BEHAVIOR.md, A.4).

use std::path::Path;
use std::time::Duration;

use super::Cmd;
use super::cmd::CmdSpec;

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
        let err: String = out.stderr.trim().chars().take(200).collect();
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
}
