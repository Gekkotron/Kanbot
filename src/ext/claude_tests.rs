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
            &core::review_prompt("https://github.com/o/r/pull/7", 7),
            dir.path(),
            "review-1",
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
    // The review runs `gh pr diff`: it gets the token.
    assert!(spec.env.contains(&("GH_TOKEN".into(), "tok".into())));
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
    // A fix runs the PR's own checks and never needs GitHub: no token.
    assert!(!fake.specs()[0].may_pass("GH_TOKEN"));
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

#[test]
fn claude_is_an_agent_with_unchanged_behaviour() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    fake.on(
        "/fake/claude",
        CmdOutput::ok(r#"{"structured_output":{"findings":[]}}"#),
    );
    let c = claude(&fake);
    let a: &dyn Agent = &c;
    assert_eq!(a.provider(), Provider::Claude);
    assert!(!a.wants_diff() && !a.runner_commits());
    let prompt = core::review_prompt("https://github.com/o/r/pull/7", 7);
    let req = ReviewReq {
        wt: Path::new("/wt"),
        pr_url: "https://github.com/o/r/pull/7",
        number: 7,
        run_dir: dir.path(),
        n: 1,
        diff: "ignored",
        prompt: &prompt,
        rereview: None,
        fallback: false,
    };
    assert!(!a.review(&req).unwrap().failed());
    assert!(
        fake.specs()[0].args[1]
            .to_string_lossy()
            .contains("gh pr diff 7")
    );
}
