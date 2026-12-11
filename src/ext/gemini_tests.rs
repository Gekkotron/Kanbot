use super::*;
use crate::ext::FakeCmd;
use crate::ext::cmd::{CmdOutput, CmdSpec};
use crate::review::core;

fn gemini<'a>(fake: &'a FakeCmd, model: Option<&str>) -> Gemini<'a> {
    Gemini::new(
        fake,
        Some(PathBuf::from("/fake/gemini")),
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

fn req<'r>(dir: &'r Path) -> ReviewReq<'r> {
    ReviewReq {
        wt: Path::new("/wt"),
        pr_url: "https://github.com/o/r/pull/7",
        number: 7,
        run_dir: dir,
        n: 1,
        diff: "the diff",
        prompt: "",
        rereview: None,
        fallback: false,
    }
}

#[test]
fn review_line_and_verdict_from_the_response() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    fake.on(
        "/fake/gemini",
        CmdOutput::ok(r#"{"response":"```json\n{\"findings\":[]}\n```","error":null}"#),
    );
    let g = gemini(&fake, Some("gemini-2.5-pro"));
    let out = g.review(&req(dir.path())).unwrap();
    assert_eq!(
        core::parse_verdict(&out.value),
        core::Verdict::Findings(vec![])
    );
    let spec = &fake.specs()[0];
    let a = argv(spec);
    assert!(a[0].starts_with("--prompt=Review pull request"), "{}", a[0]);
    assert!(a[0].contains(&format!(
        "read the diff in {}",
        dir.path().join("review-1.diff").display()
    )));
    assert_eq!(
        a[1..],
        [
            "--output-format".to_string(),
            "json".into(),
            "--approval-mode".into(),
            "default".into(),
            "--include-directories".into(),
            dir.path().display().to_string(),
            "-m".into(),
            "gemini-2.5-pro".into(),
        ]
    );
    assert_eq!(spec.cwd.as_deref(), Some(Path::new("/wt")));
    assert!(spec.env.iter().all(|(k, _)| k != "GH_TOKEN"));
    assert_eq!(
        fs::read_to_string(dir.path().join("review-1.diff")).unwrap(),
        "the diff"
    );
    assert!(dir.path().join("review-1.json").is_file());
    assert!(g.wants_diff() && g.runner_commits());
    assert_eq!(g.provider(), Provider::Gemini);
}

#[test]
fn fix_line_is_yolo() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    fake.on(
        "/fake/gemini",
        CmdOutput::ok(r#"{"response":"done","error":null}"#),
    );
    let out = gemini(&fake, None)
        .fix(Path::new("/wt"), "brief", "Gemini <x>", dir.path(), 1)
        .unwrap();
    assert!(!out.failed());
    assert_eq!(out.result(), "done");
    assert_eq!(
        argv(&fake.specs()[0]),
        [
            format!("--prompt={}", agent_fix_prompt("brief")),
            "--output-format".into(),
            "json".into(),
            "--approval-mode".into(),
            "yolo".into(),
        ]
    );
}

#[test]
fn a_brief_starting_with_a_bullet_is_one_prompt_arg_never_a_flag() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    fake.on(
        "/fake/gemini",
        CmdOutput::ok(r#"{"response":"done","error":null}"#),
    );
    let brief = "- [important] src/a.rs:3: off by one";
    gemini(&fake, Some("m"))
        .fix(Path::new("/wt"), brief, "Gemini <x>", dir.path(), 2)
        .unwrap();
    let a = argv(&fake.specs()[0]);
    // yargs reads the value after `=` verbatim, even when it starts with "-".
    assert_eq!(a[0], format!("--prompt={}", agent_fix_prompt(brief)));
    assert!(a[0].starts_with("--prompt=- [important]"));
    assert!(!a.iter().any(|x| x == "-p" || x == "--prompt"));
    assert_eq!(a.iter().filter(|x| x.contains("off by one")).count(), 1);
}

#[test]
fn a_reply_or_transcript_that_mentions_a_429_is_not_a_limit() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    fake.once(
        "/fake/gemini",
        CmdOutput {
            code: Some(1),
            stdout: r#"{"response":"Fixed the 429 handler; quota exceeded is now mapped."}"#.into(),
            stderr: "running npm test\nexpected 429 got 500\nprocess exited with code 1".into(),
            ..Default::default()
        },
    );
    let out = gemini(&fake, None).review(&req(dir.path())).unwrap();
    assert!(out.failed());
}

#[test]
fn quota_errors_are_limited_and_other_errors_are_failures() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    fake.once(
        "/fake/gemini",
        CmdOutput {
            code: Some(1),
            stdout: r#"{"error":{"message":"RESOURCE_EXHAUSTED: quota"}}"#.into(),
            ..Default::default()
        },
    );
    let err = gemini(&fake, None).review(&req(dir.path())).unwrap_err();
    assert!(matches!(err, AgentError::Limited(_)));
    fake.once(
        "/fake/gemini",
        CmdOutput::ok(r#"{"response":"","error":"boom"}"#),
    );
    let out = gemini(&fake, None).review(&req(dir.path())).unwrap();
    assert!(out.failed());
    assert_eq!(out.result(), "boom");
    fake.once("/fake/gemini", CmdOutput::ok("not json"));
    let out = gemini(&fake, None).review(&req(dir.path())).unwrap();
    assert!(out.is_error());
}
