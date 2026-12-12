use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::*;
use crate::ext::cmd::CmdOutput;
use crate::ext::fake::FakeCmd;

const TOKEN: &str = "eyJ-codex-access-SECRET";
const URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const WHAM: &str = include_str!("../domain/fixtures/usage/codex_wham.json");
const ROLLOUT: &str = include_str!("../domain/fixtures/usage/codex_rollout.jsonl");

struct Rig {
    fake: Arc<FakeCmd>,
    dir: tempfile::TempDir,
    src: CodexUsage,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeCmd::new());
    let src = CodexUsage {
        cmd: fake.clone(),
        auth_file: Some(dir.path().join("auth.json")),
        sessions_dir: Some(dir.path().join("sessions")),
        scratch: dir.path().join("scratch"),
    };
    Rig { fake, dir, src }
}

fn auth(r: &Rig, text: &str) {
    std::fs::write(r.dir.path().join("auth.json"), text).unwrap();
}

fn chatgpt(account: &str) -> String {
    format!(
        r#"{{"auth_mode":"chatgpt","OPENAI_API_KEY":null,"tokens":{{"id_token":"i","access_token":"{TOKEN}","refresh_token":"r","account_id":{account}}}}}"#
    )
}

fn scratch_files(r: &Rig) -> usize {
    std::fs::read_dir(r.dir.path().join("scratch"))
        .map(|d| d.count())
        .unwrap_or(0)
}

fn rollout(r: &Rig, day: &str, name: &str, text: &str) {
    let d = r.dir.path().join("sessions/2026/12").join(day);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join(name), text).unwrap();
}

#[test]
fn missing_or_junk_login() {
    let r = rig();
    let e = "no Codex login found: log in with codex";
    assert_eq!(r.src.fetch().unwrap_err(), e);
    auth(&r, "not json");
    assert_eq!(r.src.fetch().unwrap_err(), e);
    auth(&r, r#"{"auth_mode":"chatgpt","tokens":null}"#);
    assert_eq!(r.src.fetch().unwrap_err(), e);
    auth(&r, r#"{"tokens":{"access_token":""}}"#);
    assert_eq!(r.src.fetch().unwrap_err(), e);
    let none = CodexUsage {
        auth_file: None,
        ..rig().src
    };
    assert_eq!(none.fetch().unwrap_err(), e);
    assert!(r.fake.specs().is_empty());
}

#[test]
fn api_key_logins_have_no_usage() {
    let r = rig();
    let e = "Codex uses an API key: no plan usage to read";
    auth(
        &r,
        r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-x","tokens":null}"#,
    );
    assert_eq!(r.src.fetch().unwrap_err(), e);
    auth(&r, r#"{"OPENAI_API_KEY":"sk-x","tokens":null}"#);
    assert_eq!(r.src.fetch().unwrap_err(), e);
    assert!(r.fake.specs().is_empty());
}

#[test]
fn request_shape_and_body_passthrough() {
    let r = rig();
    auth(&r, &chatgpt(r#""acct-1""#));
    let seen = Arc::new(Mutex::new(None::<(String, u32)>));
    let s = seen.clone();
    r.fake.on_fn("curl", move |spec| {
        let path = spec
            .args
            .iter()
            .find_map(|a| a.to_str()?.strip_prefix('@'))
            .expect("header file");
        let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        *s.lock().unwrap() = Some((std::fs::read_to_string(path).unwrap(), mode));
        CmdOutput::ok(format!("{}\n200", WHAM.trim()))
    });
    let body = r.src.fetch().unwrap();
    assert_eq!(body, WHAM.trim());
    let specs = r.fake.specs();
    assert_eq!(specs.len(), 1);
    let line = specs[0].line();
    assert!(line.starts_with("curl -sS --max-time 15 -H @"), "{line}");
    assert!(
        line.ends_with(&format!("-w \n%{{http_code}} {URL}")),
        "{line}"
    );
    assert!(!line.contains("-X") && !line.contains("--data"), "{line}");
    assert!(!line.contains(TOKEN));
    let (text, mode) = seen.lock().unwrap().clone().unwrap();
    assert_eq!(
        text,
        format!(
            "Authorization: Bearer {TOKEN}\nchatgpt-account-id: acct-1\nUser-Agent: codex_cli_rs\n"
        )
    );
    assert_eq!(mode, 0o600);
    assert_eq!(scratch_files(&r), 0);
    assert!(r.src.parse(&body).unwrap().five_hour.is_some());
}

#[test]
fn null_account_id_omits_the_header() {
    let r = rig();
    auth(&r, &chatgpt("null"));
    let seen = Arc::new(Mutex::new(String::new()));
    let s = seen.clone();
    r.fake.on_fn("curl", move |spec| {
        let path = spec
            .args
            .iter()
            .find_map(|a| a.to_str()?.strip_prefix('@'))
            .unwrap();
        *s.lock().unwrap() = std::fs::read_to_string(path).unwrap();
        CmdOutput::ok("{}\n200")
    });
    r.src.fetch().unwrap();
    let text = seen.lock().unwrap().clone();
    assert_eq!(
        text,
        format!("Authorization: Bearer {TOKEN}\nUser-Agent: codex_cli_rs\n")
    );
}

#[test]
fn http_errors_do_not_fall_back_and_hide_the_token() {
    let r = rig();
    auth(&r, &chatgpt("null"));
    rollout(&r, "01", "rollout-a.jsonl", ROLLOUT);
    r.fake.once(
        "curl",
        CmdOutput::ok(format!(
            "{{\"error\":{{\"message\":\"bad {TOKEN}\"}}}}\n401"
        )),
    );
    let e = r.src.fetch().unwrap_err();
    assert_eq!(e, "usage request failed: HTTP 401: bad [redacted]");
    r.fake
        .once("curl", CmdOutput::fail(1, format!("{TOKEN} boom")));
    let e = r.src.fetch().unwrap_err();
    assert!(!e.contains(TOKEN));
    assert_eq!(scratch_files(&r), 0);
}

#[test]
fn network_failure_falls_back_to_the_newest_rollout() {
    for code in [6, 7, 28, 35, 52, 56] {
        let r = rig();
        auth(&r, &chatgpt("null"));
        rollout(
            &r,
            "11",
            "rollout-old.jsonl",
            "{\"payload\":{\"rate_limits\":{\"primary\":{\"used_percent\":1,\"window_minutes\":300,\"resets_at\":1}}}}\n",
        );
        rollout(&r, "12", "rollout-new.jsonl", ROLLOUT);
        r.fake
            .on("curl", CmdOutput::fail(code, "curl: (6) no route"));
        let body = r.src.fetch().unwrap();
        let reading = r.src.parse(&body).unwrap();
        assert_eq!(reading.five_hour.unwrap().pct, 42.0, "exit {code}");
        assert_eq!(reading.week.unwrap().pct, 13.0);
    }
}

#[test]
fn timeout_falls_back_too() {
    let r = rig();
    auth(&r, &chatgpt("null"));
    rollout(&r, "12", "rollout-new.jsonl", ROLLOUT);
    r.fake.on(
        "curl",
        CmdOutput {
            code: None,
            timed_out: true,
            ..Default::default()
        },
    );
    assert!(r.src.fetch().is_ok());
}

#[test]
fn network_failure_without_a_usable_rollout_keeps_the_curl_error() {
    let r = rig();
    auth(&r, &chatgpt("null"));
    r.fake.on(
        "curl",
        CmdOutput::fail(6, "curl: (6) Could not resolve host"),
    );
    assert_eq!(
        r.src.fetch().unwrap_err(),
        "usage request failed: curl: (6) Could not resolve host"
    );
    rollout(
        &r,
        "12",
        "rollout-new.jsonl",
        "{\"type\":\"session_meta\"}\n",
    );
    assert!(
        r.src
            .fetch()
            .unwrap_err()
            .starts_with("usage request failed: curl")
    );
}

#[test]
fn from_process_resolves_an_auth_file() {
    let u = CodexUsage::from_process(Arc::new(FakeCmd::new()), PathBuf::from("s"));
    assert!(u.auth_file.unwrap().ends_with("auth.json"));
    assert!(u.sessions_dir.unwrap().ends_with("sessions"));
}

#[test]
fn big_rollout_is_read_from_the_tail_only() {
    let r = rig();
    auth(&r, &chatgpt("null"));
    r.fake.on("curl", CmdOutput::fail(7, "refused"));
    let filler = format!("{{\"type\":\"x\",\"pad\":\"{}\"}}\n", "a".repeat(1000));
    let big = filler.repeat(1000);
    assert!(big.len() > ROLLOUT_TAIL as usize);
    let last = ROLLOUT.lines().last().unwrap();
    rollout(
        &r,
        "12",
        "rollout-big.jsonl",
        &format!("{big}{last}\n{filler}"),
    );
    let body = r.src.fetch().unwrap();
    assert_eq!(r.src.parse(&body).unwrap().five_hour.unwrap().pct, 42.0);
}

#[test]
fn rate_limits_before_the_tail_window_are_not_read() {
    let r = rig();
    auth(&r, &chatgpt("null"));
    r.fake.on("curl", CmdOutput::fail(7, "refused"));
    let filler = format!("{{\"type\":\"x\",\"pad\":\"{}\"}}\n", "a".repeat(1000));
    let last = ROLLOUT.lines().last().unwrap();
    rollout(
        &r,
        "12",
        "rollout-old.jsonl",
        &format!("{last}\n{}", filler.repeat(1000)),
    );
    assert_eq!(r.src.fetch().unwrap_err(), "usage request failed: refused");
}

#[test]
fn oversized_auth_file_is_malformed() {
    let r = rig();
    let pad = " ".repeat(crate::ext::usage::JSON_MAX as usize);
    auth(&r, &format!("{}{pad}", chatgpt("null")));
    assert_eq!(
        r.src.fetch().unwrap_err(),
        "no Codex login found: log in with codex"
    );
    assert!(r.fake.specs().is_empty());
}
