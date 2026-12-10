use super::*;
use crate::ext::FakeCmd;
use crate::ext::cmd::{CmdOutput, CmdSpec};

fn codex<'a>(fake: &'a FakeCmd, model: Option<&str>) -> Codex<'a> {
    Codex::new(
        fake,
        Some(PathBuf::from("/fake/codex")),
        vec![("PATH".into(), "/bin".into())],
        model.map(String::from),
    )
}

fn argv(spec: &CmdSpec) -> Vec<String> {
    spec.args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// A codex that writes `reply` to its `-o` file.
fn replying(fake: &FakeCmd, reply: &'static str) {
    fake.on_fn("/fake/codex", move |spec| {
        let a = argv(spec);
        let i = a.iter().position(|x| x == "-o").unwrap();
        fs::write(&a[i + 1], reply).unwrap();
        CmdOutput::ok("")
    });
}

fn req<'r>(dir: &'r Path) -> ReviewReq<'r> {
    ReviewReq {
        wt: Path::new("/wt"),
        pr_url: "https://github.com/o/r/pull/7",
        number: 7,
        run_dir: dir,
        n: 2,
        diff: "diff --git a b",
        prompt: "",
        rereview: None,
    }
}

#[test]
fn review_line_diff_file_and_verdict() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    replying(&fake, "```json\n{\"findings\":[]}\n```");
    let c = codex(&fake, Some("gpt-5"));
    let out = c.review(&req(dir.path())).unwrap();
    assert!(!out.failed());
    assert_eq!(
        core::parse_verdict(&out.value),
        core::Verdict::Findings(vec![])
    );
    let spec = &fake.specs()[0];
    let a = argv(spec);
    let d = dir.path();
    assert_eq!(
        a[..9],
        [
            "exec".to_string(),
            "--skip-git-repo-check".into(),
            "--sandbox".into(),
            "read-only".into(),
            "--output-schema".into(),
            d.join("verdict-schema.json").display().to_string(),
            "-o".into(),
            d.join("review-2.out").display().to_string(),
            "-m".into(),
        ]
    );
    assert_eq!(a[9], "gpt-5");
    assert!(a[10].contains(&format!(
        "read the diff in {}",
        d.join("review-2.diff").display()
    )));
    assert_eq!(a.len(), 11);
    assert_eq!(spec.cwd.as_deref(), Some(Path::new("/wt")));
    assert_eq!(spec.timeout, Some(CLAUDE_TIMEOUT));
    assert_eq!(
        fs::read_to_string(d.join("review-2.diff")).unwrap(),
        "diff --git a b"
    );
    assert_eq!(
        fs::read_to_string(d.join("verdict-schema.json")).unwrap(),
        core::strict_verdict_schema().to_string(),
        "codex needs the strict schema"
    );
    assert!(d.join("review-2.json").is_file());
    assert!(c.wants_diff() && c.runner_commits());
    assert_eq!(c.provider(), Provider::Codex);
}

#[test]
fn env_is_passed_through_and_never_gains_a_token() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    replying(&fake, "{\"findings\":[]}");
    codex(&fake, None).review(&req(dir.path())).unwrap();
    let env = &fake.specs()[0].env;
    assert_eq!(env.len(), 1);
    assert_eq!(env[0].0, "PATH");
    assert!(env.iter().all(|(k, _)| k != "GH_TOKEN"));
}

#[test]
fn fix_line_is_workspace_write_without_commit() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    replying(&fake, "done");
    let out = codex(&fake, None)
        .fix(Path::new("/wt"), "brief", "Codex <x>", dir.path(), 3)
        .unwrap();
    assert!(!out.failed());
    let a = argv(&fake.specs()[0]);
    assert_eq!(
        a[..8],
        [
            "exec".to_string(),
            "--skip-git-repo-check".into(),
            "--sandbox".into(),
            "workspace-write".into(),
            "-c".into(),
            "sandbox_workspace_write.network_access=true".into(),
            "-o".into(),
            dir.path().join("fix-3.out").display().to_string(),
        ]
    );
    assert_eq!(a[8], agent_fix_prompt("brief"));
    assert_eq!(a.len(), 9);
    assert!(dir.path().join("fix-3.json").is_file());
}

#[test]
fn a_failed_run_with_a_limit_text_is_limited() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    fake.on(
        "/fake/codex",
        CmdOutput::fail(1, "You've hit your usage limit. Try again later."),
    );
    let err = codex(&fake, None).review(&req(dir.path())).unwrap_err();
    assert!(matches!(err, AgentError::Limited(t) if t.contains("usage limit")));
}

#[test]
fn missing_binary_and_unreadable_reply() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    let none = Codex::new(&fake, None, vec![], None);
    assert_eq!(
        none.review(&req(dir.path())).unwrap_err(),
        AgentError::Unavailable
    );
    replying(&fake, "I think it is fine");
    let out = codex(&fake, None).review(&req(dir.path())).unwrap();
    assert!(matches!(
        core::parse_verdict(&out.value),
        core::Verdict::Unreadable(_)
    ));
}
