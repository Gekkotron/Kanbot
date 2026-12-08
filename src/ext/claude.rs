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

    /// The review: reads the diff, answers with findings in the structured output.
    pub fn review(
        &self,
        wt: &Path,
        pr_url: &str,
        number: i64,
        run_dir: &Path,
        n: u32,
    ) -> Result<ClaudeOut, ClaudeError> {
        let mut args = vec![
            "-p".to_string(),
            core::review_prompt(pr_url, number),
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
mod tests {
    use super::*;
    use crate::ext::FakeCmd;
    use crate::ext::cmd::CmdOutput;

    fn claude(fake: &FakeCmd) -> Claude<'_> {
        Claude::new(
            fake,
            Some(PathBuf::from("/fake/claude")),
            vec![("GH_TOKEN".into(), "tok".into())],
            Some("opus".into()),
        )
    }

    #[test]
    fn review_line_is_the_documented_one() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeCmd::new();
        fake.on(
            "/fake/claude",
            CmdOutput::ok(r#"{"structured_output":{"findings":[]}}"#),
        );
        let out = claude(&fake)
            .review(
                Path::new("/wt"),
                "https://github.com/o/r/pull/7",
                7,
                dir.path(),
                1,
            )
            .unwrap();
        assert!(!out.failed());
        let spec = &fake.specs()[0];
        let args: Vec<String> = spec
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args[0], "-p");
        assert!(args[1].starts_with("Review pull request https://github.com/o/r/pull/7"));
        assert_eq!(
            args[2..8],
            [
                "--output-format",
                "json",
                "--json-schema",
                &core::verdict_schema().to_string(),
                "--permission-mode",
                "dontAsk"
            ]
        );
        assert_eq!(
            args[8..],
            [
                "--allowedTools",
                "Bash",
                "Read",
                "Grep",
                "Glob",
                "--disallowedTools",
                "Bash(git push:*)",
                "Bash(gh pr merge:*)",
                "Bash(git rebase:*)",
                "--model",
                "opus"
            ]
        );
        assert_eq!(spec.cwd.as_deref(), Some(Path::new("/wt")));
        assert_eq!(spec.timeout, Some(CLAUDE_TIMEOUT));
        assert!(dir.path().join("review-1.json").is_file());
    }

    #[test]
    fn fix_line_allows_edit_and_write() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeCmd::new();
        fake.on("/fake/claude", CmdOutput::ok(r#"{"result":"done"}"#));
        let out = claude(&fake)
            .fix(
                Path::new("/wt"),
                "[important] a — b",
                "Co <c@x.test>",
                dir.path(),
                2,
            )
            .unwrap();
        assert_eq!(out.result(), "done");
        let args: Vec<String> = fake.specs()[0]
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args[1].contains("`Co-Authored-By: Co <c@x.test>`"));
        assert_eq!(
            args[2..10],
            [
                "--output-format",
                "json",
                "--permission-mode",
                "dontAsk",
                "--allowedTools",
                "Bash",
                "Read",
                "Edit"
            ]
        );
        assert!(dir.path().join("fix-2.log").is_file());
    }

    #[test]
    fn non_json_output_becomes_an_error_object() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeCmd::new();
        fake.once("/fake/claude", CmdOutput::ok("not json at all"));
        fake.once("/fake/claude", CmdOutput::fail(2, "bad flag"));
        let c = claude(&fake);
        let a = c.fix(Path::new("/wt"), "x", "c", dir.path(), 1).unwrap();
        assert!(a.is_error() && a.result() == "not json at all" && a.failed());
        let b = c.fix(Path::new("/wt"), "x", "c", dir.path(), 1).unwrap();
        assert_eq!(
            (b.result(), b.rc, b.stderr.as_str()),
            ("no output", Some(2), "bad flag")
        );
    }

    #[test]
    fn timeout_unavailable_and_spawn_errors() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeCmd::new();
        fake.once(
            "/fake/claude",
            CmdOutput {
                timed_out: true,
                ..Default::default()
            },
        );
        let c = claude(&fake);
        assert_eq!(
            c.fix(Path::new("/wt"), "x", "c", dir.path(), 1)
                .unwrap_err(),
            ClaudeError::Timeout
        );
        assert!(matches!(
            c.fix(Path::new("/wt"), "x", "c", dir.path(), 1)
                .unwrap_err(),
            ClaudeError::Spawn(_)
        ));
        let none = Claude::new(&fake, None, vec![], None);
        assert_eq!(
            none.fix(Path::new("/wt"), "x", "c", dir.path(), 1)
                .unwrap_err(),
            ClaudeError::Unavailable
        );
    }

    #[test]
    fn binary_discovery_order() {
        let fake = FakeCmd::new();
        let home = tempfile::tempdir().unwrap();
        // 1. CLAUDE_BIN wins, even when it does not exist.
        assert_eq!(
            resolve_bin(&fake, "/bin", Some("/x/claude"), Some(home.path())),
            Some(PathBuf::from("/x/claude"))
        );
        // 2. nothing anywhere.
        fake.once("which claude", CmdOutput::fail(1, ""));
        assert_eq!(resolve_bin(&fake, "/bin", None, Some(home.path())), None);
        // 3. `which`.
        fake.once("which claude", CmdOutput::ok("/opt/bin/claude\n"));
        assert_eq!(
            resolve_bin(&fake, "/bin", None, Some(home.path())),
            Some(PathBuf::from("/opt/bin/claude"))
        );
        // 4. the desktop app, newest first.
        fake.once("which claude", CmdOutput::fail(1, ""));
        let app = home
            .path()
            .join("Library/Application Support/Claude/claude-code/1.2.3/claude.app/Contents/MacOS");
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("claude"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(app.join("claude"), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            resolve_bin(&fake, "/bin", None, Some(home.path())),
            Some(app.join("claude"))
        );
        // 5. ~/.local/bin/claude beats `which` and the app.
        let local = home.path().join(".local/bin");
        fs::create_dir_all(&local).unwrap();
        fs::write(local.join("claude"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(local.join("claude"), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            resolve_bin(&fake, "/bin", None, Some(home.path())),
            Some(local.join("claude"))
        );
    }
}
