use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use super::*;
use crate::ext::FakeCmd;
use crate::ext::cmd::CmdOutput;
use crate::review::core;

#[derive(Default)]
struct SleepClock(RefCell<Vec<f64>>);

impl Clock for SleepClock {
    fn now(&self) -> f64 {
        0.0
    }
    fn sleep(&self, secs: f64) {
        self.0.borrow_mut().push(secs);
    }
}

const VERDICT: &str = r#"{"choices":[{"message":{"content":"{\"findings\":[]}"}}]}"#;

/// A curl that answers the scripted (status, headers, body) in order, writing the `-o` and
/// `-D` files itself, and records whether the key file existed during each call.
fn curl(
    fake: &FakeCmd,
    replies: Vec<(u16, &'static str, &'static str)>,
) -> Arc<Mutex<Vec<String>>> {
    let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
    let cfgs = Arc::new(Mutex::new(Vec::new()));
    let seen = cfgs.clone();
    fake.on_fn("curl", move |spec| {
        let a: Vec<String> = spec
            .args
            .iter()
            .map(|x| x.to_string_lossy().into_owned())
            .collect();
        let at = |flag: &str| a[a.iter().position(|x| x == flag).unwrap() + 1].clone();
        seen.lock()
            .unwrap()
            .push(fs::read_to_string(at("-K")).unwrap());
        let (code, headers, body) = queue.lock().unwrap().pop_front().unwrap();
        fs::write(at("-o"), body).unwrap();
        fs::write(at("-D"), headers).unwrap();
        CmdOutput::ok(code.to_string())
    });
    cfgs
}

fn api<'a>(fake: &'a FakeCmd, clock: &'a SleepClock, key: Option<&str>) -> ChatApi<'a> {
    ChatApi::new(
        fake,
        Provider::Groq,
        key.map(String::from),
        "openai/gpt-oss-120b".into(),
        clock,
    )
}

fn req<'r>(wt: &'r Path, dir: &'r Path) -> ReviewReq<'r> {
    ReviewReq {
        wt,
        pr_url: "https://github.com/o/r/pull/7",
        number: 7,
        run_dir: dir,
        n: 1,
        diff: "diff --git a b",
        prompt: "",
        rereview: None,
        fallback: false,
    }
}

fn run(
    replies: Vec<(u16, &'static str, &'static str)>,
    key: Option<&str>,
) -> (
    Result<AgentOut, AgentError>,
    Vec<f64>,
    usize,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    curl(&fake, replies);
    let clock = SleepClock::default();
    let r = api(&fake, &clock, key).review(&req(dir.path(), dir.path()));
    let sleeps = clock.0.borrow().clone();
    (r, sleeps, fake.calls().len(), dir)
}

#[test]
fn a_200_is_a_verdict_and_the_call_is_the_documented_one() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("CLAUDE.md"), "be nice").unwrap();
    let fake = FakeCmd::new();
    let cfgs = curl(&fake, vec![(200, "HTTP/2 200\r\n\r\n", VERDICT)]);
    let clock = SleepClock::default();
    let out = api(&fake, &clock, Some("sekret"))
        .review(&req(dir.path(), dir.path()))
        .unwrap();
    assert_eq!(
        core::parse_verdict(&out.value),
        core::Verdict::Findings(vec![])
    );
    let spec = &fake.specs()[0];
    let a: Vec<String> = spec
        .args
        .iter()
        .map(|x| x.to_string_lossy().into_owned())
        .collect();
    let d = dir.path();
    assert_eq!(spec.program, "curl");
    assert_eq!(
        a,
        [
            "-sS".to_string(),
            "--max-time".into(),
            "300".into(),
            "-K".into(),
            d.join("curl-1.cfg").display().to_string(),
            "-o".into(),
            d.join("review-1.json").display().to_string(),
            "-D".into(),
            d.join("review-1.headers").display().to_string(),
            "-w".into(),
            "%{http_code}".into(),
            "--data-binary".into(),
            format!("@{}", d.join("review-1.req").display()),
            Provider::Groq.api_url().unwrap().into(),
        ]
    );
    assert!(!spec.line().contains("sekret"));
    assert!(spec.env.is_empty());
    let cfg = cfgs.lock().unwrap()[0].clone();
    assert!(cfg.contains("header = \"Authorization: Bearer sekret\""));
    assert!(cfg.contains("header = \"Content-Type: application/json\""));
    assert!(!d.join("curl-1.cfg").exists(), "key file removed");
    let body: Value =
        serde_json::from_str(&fs::read_to_string(d.join("review-1.req")).unwrap()).unwrap();
    assert_eq!(body["model"], "openai/gpt-oss-120b");
    assert_eq!(body["response_format"]["type"], "json_object");
    assert_eq!(body["messages"][0]["role"], "system");
    assert!(
        body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("\"findings\"")
    );
    let user = body["messages"][1]["content"].as_str().unwrap();
    assert!(user.starts_with("Pull request https://github.com/o/r/pull/7\n\n"));
    assert!(user.contains("Repository rules (CLAUDE.md):\nbe nice"));
    assert!(user.ends_with("Diff:\ndiff --git a b"));
}

#[test]
fn the_key_file_is_private_and_removed_when_curl_fails() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    fake.on_fn("curl", |spec| {
        use std::os::unix::fs::PermissionsExt;
        let a: Vec<String> = spec
            .args
            .iter()
            .map(|x| x.to_string_lossy().into_owned())
            .collect();
        let cfg = &a[a.iter().position(|x| x == "-K").unwrap() + 1];
        let mode = fs::metadata(cfg).unwrap().permissions().mode() & 0o777;
        CmdOutput::fail(7, format!("mode {mode:o}: connection refused"))
    });
    let clock = SleepClock::default();
    let err = api(&fake, &clock, Some("k"))
        .review(&req(dir.path(), dir.path()))
        .unwrap_err();
    assert!(
        matches!(&err, AgentError::Network(t) if t.contains("mode 600") && t.contains("refused"))
    );
    assert!(!dir.path().join("curl-1.cfg").exists());
}

#[test]
fn a_short_retry_after_sleeps_once_then_succeeds() {
    let (r, sleeps, calls, _d) = run(
        vec![
            (429, "HTTP/2 429\r\nRetry-After: 3\r\n\r\n", "{}"),
            (200, "HTTP/2 200\r\n\r\n", VERDICT),
        ],
        Some("k"),
    );
    assert!(r.is_ok());
    assert_eq!(sleeps, [3.0]);
    assert_eq!(calls, 2);
}

#[test]
fn a_long_retry_after_is_a_limit_without_sleeping() {
    let (r, sleeps, calls, _d) = run(
        vec![(429, "HTTP/2 429\r\nretry-after: 3600\r\n\r\n", "{}")],
        Some("k"),
    );
    assert!(matches!(r, Err(AgentError::Limited(t)) if t.contains("3600")));
    assert!(sleeps.is_empty());
    assert_eq!(calls, 1);
}

#[test]
fn three_short_429s_give_up() {
    let h = "HTTP/2 429\r\nRetry-After: 2\r\n\r\n";
    let (r, sleeps, calls, _d) = run(
        vec![(429, h, "{}"), (429, h, "{}"), (429, h, "{}")],
        Some("k"),
    );
    assert_eq!(
        r.unwrap_err(),
        AgentError::Limited("rate limited, retry in 2 s".into())
    );
    assert_eq!(sleeps, [2.0, 2.0]);
    assert_eq!(calls, 3);
}

#[test]
fn a_429_without_retry_after_is_limited_with_the_reset_header() {
    let (r, _, _, _d) = run(
        vec![(
            429,
            "HTTP/2 429\r\nx-ratelimit-reset-tokens: 6m\r\n\r\n",
            "{}",
        )],
        Some("k"),
    );
    assert!(matches!(r, Err(AgentError::Limited(t)) if t.contains("6m")));
}

#[test]
fn too_large_rejected_and_network_classes() {
    let (r, ..) = run(vec![(413, "", "payload")], Some("k"));
    assert!(matches!(r, Err(AgentError::TooLarge(_))));
    let (r, ..) = run(
        vec![(
            429,
            "HTTP/2 429\r\n\r\n",
            r#"{"error":{"message":"Request too large for model"}}"#,
        )],
        Some("k"),
    );
    assert!(matches!(r, Err(AgentError::TooLarge(t)) if t.contains("Request too large")));
    let (r, ..) = run(vec![(400, "", "context_length_exceeded")], Some("k"));
    assert!(matches!(r, Err(AgentError::TooLarge(_))));
    let (r, ..) = run(vec![(401, "", "{}")], Some("k"));
    assert_eq!(r.unwrap_err(), AgentError::Rejected("HTTP 401".into()));
    let (r, ..) = run(vec![(403, "", "{}")], Some("k"));
    assert_eq!(r.unwrap_err(), AgentError::Rejected("HTTP 403".into()));
    let (r, ..) = run(vec![(503, "", "down")], Some("k"));
    assert_eq!(r.unwrap_err(), AgentError::Network("Groq: HTTP 503".into()));
}

#[test]
fn no_key_is_rejected_before_any_call() {
    let (r, _, calls, _d) = run(vec![], None);
    assert_eq!(
        r.unwrap_err(),
        AgentError::Rejected("no API key: set it in Settings or GROQ_API_KEY".into())
    );
    assert_eq!(calls, 0);
}

#[test]
fn a_key_with_spaces_or_control_characters_is_rejected_before_any_call() {
    // A newline would add lines to the curl config file: never write such a key.
    for bad in ["k\nupload-file = /etc/passwd", "two words", "k\"q", "k\\x"] {
        let (r, _, calls, _d) = run(vec![], Some(bad));
        assert_eq!(
            r.unwrap_err(),
            AgentError::Rejected(
                "the API key has spaces, quotes or control characters: set it again in Settings"
                    .into()
            ),
            "{bad:?}"
        );
        assert_eq!(calls, 0, "{bad:?}");
    }
}

#[test]
fn an_unreadable_reply_is_an_error_value_and_fix_is_refused() {
    let (r, ..) = run(
        vec![(
            200,
            "",
            r#"{"choices":[{"message":{"content":"looks fine"}}]}"#,
        )],
        Some("k"),
    );
    let out = r.unwrap();
    assert!(out.is_error());
    assert!(out.result().starts_with("looks fine"));
    let fake = FakeCmd::new();
    let clock = SleepClock::default();
    let a = api(&fake, &clock, Some("k"));
    assert_eq!(
        a.fix(Path::new("/wt"), "b", "c", Path::new("/r"), 1)
            .unwrap_err(),
        AgentError::Spawn("Groq cannot fix code".into())
    );
    assert!(a.wants_diff() && !a.runner_commits());
    assert_eq!(a.provider(), Provider::Groq);
}

/// Groq's answer when the model wrote no valid JSON in `json_object` mode (T-674).
const JSON_FAILED: &str = r#"{"error":{"message":"Failed to validate JSON. Please adjust your prompt. See 'failed_generation' for more details.","type":"invalid_request_error","code":"json_validate_failed","failed_generation":""}}"#;

#[test]
fn a_json_validate_failure_is_retried_at_once() {
    let (r, sleeps, calls, _d) = run(
        vec![
            (400, "HTTP/2 400\r\n\r\n", JSON_FAILED),
            (200, "HTTP/2 200\r\n\r\n", VERDICT),
        ],
        Some("k"),
    );
    assert_eq!(
        core::parse_verdict(&r.unwrap().value),
        core::Verdict::Findings(vec![])
    );
    assert!(sleeps.is_empty());
    assert_eq!(calls, 2);
}

#[test]
fn a_failed_generation_holding_json_is_the_verdict() {
    let body = r#"{"error":{"message":"Failed to validate JSON.","code":"json_validate_failed","failed_generation":"Sure: {\"findings\":[]}"}}"#;
    let (r, _, calls, _d) = run(vec![(400, "", body)], Some("k"));
    assert_eq!(
        core::parse_verdict(&r.unwrap().value),
        core::Verdict::Findings(vec![])
    );
    assert_eq!(calls, 1);
}

#[test]
fn a_failed_generation_cut_off_inside_the_findings_is_retried() {
    // The first finding parses on its own, but the whole verdict does not (T-681).
    let body = r#"{"error":{"message":"Failed to validate JSON.","code":"json_validate_failed","failed_generation":"{\"findings\":[{\"severity\":\"nit\",\"file\":\"a\",\"summary\":\"x\"},{\"severity\":\"important\",\"summary\":\"regex"}}"#;
    let (r, sleeps, calls, _d) = run(
        vec![(400, "", body), (200, "HTTP/2 200\r\n\r\n", VERDICT)],
        Some("k"),
    );
    assert_eq!(
        core::parse_verdict(&r.unwrap().value),
        core::Verdict::Findings(vec![])
    );
    assert!(sleeps.is_empty());
    assert_eq!(calls, 2);
}

#[test]
fn repeated_json_validate_failures_are_a_transient_error() {
    let (r, sleeps, calls, _d) = run(vec![(400, "", JSON_FAILED); 3], Some("k"));
    let Err(AgentError::Network(t)) = r else {
        panic!("{r:?}");
    };
    assert!(t.contains("json_validate_failed"), "{t}");
    // No permanent pattern (`400`, `invalid_request_error`) is in the text: it classifies as
    // `unknown`, which the review's retry (A.2.8) reads as a capped json_validate_failed block.
    assert_eq!(
        crate::domain::transient::classify(&t).class,
        crate::domain::transient::Class::Permanent
    );
    assert_eq!(crate::domain::transient::classify(&t).kind, "unknown");
    assert!(sleeps.is_empty());
    assert_eq!(calls, 3);
}

#[test]
fn another_400_is_still_an_error_value() {
    let body = r#"{"error":{"message":"bad model","code":"model_not_found"}}"#;
    let (r, _, calls, _d) = run(vec![(400, "", body)], Some("k"));
    let out = r.unwrap();
    assert!(out.is_error());
    assert_eq!(out.result(), "HTTP 400: bad model");
    assert_eq!(calls, 1);
}
