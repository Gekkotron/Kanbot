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
        fallback: false,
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
    assert_eq!(a[10], "--", "the prompt is never read as a flag");
    assert!(a[11].contains(&format!(
        "read the diff in {}",
        d.join("review-2.diff").display()
    )));
    assert_eq!(a.len(), 12);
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
    assert_eq!(a[8], "--");
    assert_eq!(a[9], agent_fix_prompt("brief"));
    assert_eq!(a.len(), 10);
    assert!(dir.path().join("fix-3.json").is_file());
}

#[test]
fn a_brief_that_starts_with_a_dash_follows_the_end_of_options() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    replying(&fake, "done");
    let brief = "- fix the flaky test\n- rename x";
    codex(&fake, Some("o3"))
        .fix(Path::new("/wt"), brief, "Codex <x>", dir.path(), 1)
        .unwrap();
    let a = argv(&fake.specs()[0]);
    let prompt = a.iter().position(|x| x.starts_with("- fix")).unwrap();
    assert_eq!(prompt, a.len() - 1, "the prompt is the last argument");
    assert_eq!(a[prompt - 1], "--");
    assert_eq!(a[prompt], agent_fix_prompt(brief));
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
fn a_failed_run_whose_transcript_quotes_a_429_is_a_failure_not_a_limit() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    fake.on(
        "/fake/codex",
        CmdOutput {
            code: Some(1),
            stdout: "The handler now returns quota exceeded (429).".into(),
            stderr: "exec: cargo test\nassert_eq!(status, 429) failed\nERROR: turn failed\n".into(),
            ..Default::default()
        },
    );
    let out = codex(&fake, None).review(&req(dir.path())).unwrap();
    assert!(out.failed());
}

#[test]
fn a_quoted_node_error_429_in_stderr_is_the_real_failure_not_a_limit() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    fake.on(
        "/fake/codex",
        CmdOutput {
            code: Some(1),
            stderr: "exec: npm test\nError: Request failed with status code 429\n\
    at createError (axios/lib/core/createError.js:16:15)\nERROR: turn failed\n"
                .into(),
            ..Default::default()
        },
    );
    let out = codex(&fake, None).review(&req(dir.path())).unwrap();
    assert!(out.failed());
    assert!(
        out.result().contains("ERROR: turn failed"),
        "{}",
        out.result()
    );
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

/// A retry shares the first attempt's stem (T-683): a codex that crashes before writing its
/// `-o` file must not hand back the first attempt's reply.
#[test]
fn a_retry_that_writes_no_reply_never_reads_the_first_attempts() {
    let dir = tempfile::tempdir().unwrap();
    let first = FakeCmd::new();
    replying(&first, "{\"findings\":[]}");
    assert!(
        !codex(&first, None)
            .review(&req(dir.path()))
            .unwrap()
            .failed()
    );
    let retry = FakeCmd::new();
    retry.on("/fake/codex", CmdOutput::fail(1, "ERROR: stream crashed"));
    let out = codex(&retry, None).review(&req(dir.path())).unwrap();
    assert!(out.failed());
    assert_eq!(out.result(), "ERROR: stream crashed");
}
