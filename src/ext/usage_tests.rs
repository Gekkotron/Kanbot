use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};

use super::*;
use crate::ext::cmd::CmdOutput;
use crate::ext::fake::FakeCmd;

const TOKEN: &str = "sk-ant-oat01-SECRET";
const NOW: i64 = 1_765_000_000_000;

fn now() -> i64 {
    NOW
}

fn login(expires: i64) -> String {
    format!(
        r#"{{"claudeAiOauth":{{"accessToken":"{TOKEN}","refreshToken":"r","expiresAt":{expires}}}}}"#
    )
}

struct Rig {
    fake: Arc<FakeCmd>,
    dir: tempfile::TempDir,
    src: ClaudeUsage,
}

fn rig(keychain: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeCmd::new());
    let src = ClaudeUsage {
        cmd: fake.clone(),
        keychain,
        user: Some("me".into()),
        creds_file: Some(dir.path().join("creds.json")),
        scratch: dir.path().join("scratch"),
        now_ms: now,
    };
    Rig { fake, dir, src }
}

fn scratch_files(r: &Rig) -> usize {
    std::fs::read_dir(r.dir.path().join("scratch"))
        .map(|d| d.count())
        .unwrap_or(0)
}

fn ok_body() -> CmdOutput {
    CmdOutput::ok("{\"five_hour\":null}\n200")
}

#[test]
fn keychain_hit_and_200_passthrough() {
    let r = rig(true);
    r.fake.on(
        "security find-generic-password",
        CmdOutput::ok(login(NOW + 1000)),
    );
    r.fake.on("curl", ok_body());
    assert_eq!(r.src.fetch().unwrap(), "{\"five_hour\":null}");
    let specs = r.fake.specs();
    assert_eq!(
        specs[0].line(),
        "security find-generic-password -s Claude Code-credentials -a me -w"
    );
    assert_eq!(specs[0].timeout, Some(STEP_TIMEOUT));
    assert!(specs[1].line().starts_with("curl -sS --max-time 15 -H @"));
    assert!(
        specs[1]
            .line()
            .ends_with(&format!("-w \n%{{http_code}} {USAGE_URL}"))
    );
}

#[test]
fn keychain_miss_falls_back_to_the_file() {
    let r = rig(true);
    r.fake.on("security", CmdOutput::fail(44, "not found"));
    r.fake.on("curl", ok_body());
    std::fs::write(r.dir.path().join("creds.json"), login(NOW + 1000)).unwrap();
    assert!(r.src.fetch().is_ok());
}

#[test]
fn keychain_junk_falls_back_to_the_file() {
    let r = rig(true);
    r.fake.on("security", CmdOutput::ok("not json"));
    r.fake.on("curl", ok_body());
    std::fs::write(r.dir.path().join("creds.json"), login(NOW + 1000)).unwrap();
    assert!(r.src.fetch().is_ok());
}

#[test]
fn no_keychain_call_when_off() {
    let r = rig(false);
    r.fake.on("curl", ok_body());
    std::fs::write(r.dir.path().join("creds.json"), login(NOW + 1000)).unwrap();
    r.src.fetch().unwrap();
    assert!(r.fake.calls().iter().all(|c| !c.starts_with("security")));
}

#[test]
fn nothing_found_is_a_clear_error() {
    let r = rig(true);
    r.fake.missing("security");
    assert_eq!(
        r.src.fetch().unwrap_err(),
        "no Claude login found: log in with claude"
    );
    assert!(r.fake.calls().iter().all(|c| !c.starts_with("curl")));
}

#[test]
fn empty_token_counts_as_missing() {
    let r = rig(false);
    std::fs::write(
        r.dir.path().join("creds.json"),
        r#"{"claudeAiOauth":{"accessToken":"","expiresAt":9999999999999}}"#,
    )
    .unwrap();
    assert!(r.src.fetch().unwrap_err().starts_with("no Claude login"));
}

#[test]
fn expired_login_is_refused_without_a_request() {
    let r = rig(false);
    std::fs::write(r.dir.path().join("creds.json"), login(NOW)).unwrap();
    let e = r.src.fetch().unwrap_err();
    assert_eq!(
        e,
        "the Claude login has expired; it renews the next time Claude Code runs"
    );
    assert!(r.fake.specs().is_empty());
}

#[test]
fn http_401_carries_the_api_message() {
    let r = rig(false);
    std::fs::write(r.dir.path().join("creds.json"), login(NOW + 1000)).unwrap();
    r.fake.on(
        "curl",
        CmdOutput::ok(
            "{\"type\":\"error\",\"error\":{\"type\":\"authentication_error\",\"message\":\"OAuth access token is invalid.\"}}\n401",
        ),
    );
    assert_eq!(
        r.src.fetch().unwrap_err(),
        "usage request failed: HTTP 401: OAuth access token is invalid."
    );
}

#[test]
fn http_error_without_json_has_only_the_code() {
    let r = rig(false);
    std::fs::write(r.dir.path().join("creds.json"), login(NOW + 1000)).unwrap();
    r.fake.on("curl", CmdOutput::ok("<html>\n502"));
    assert_eq!(r.src.fetch().unwrap_err(), "usage request failed: HTTP 502");
}

#[test]
fn curl_failures() {
    let r = rig(false);
    std::fs::write(r.dir.path().join("creds.json"), login(NOW + 1000)).unwrap();
    r.fake.once(
        "curl",
        CmdOutput::fail(6, "curl: (6) Could not resolve host\nmore"),
    );
    assert_eq!(
        r.src.fetch().unwrap_err(),
        "usage request failed: curl: (6) Could not resolve host"
    );
    r.fake.once(
        "curl",
        CmdOutput {
            code: None,
            timed_out: true,
            ..Default::default()
        },
    );
    assert_eq!(
        r.src.fetch().unwrap_err(),
        "usage request failed: timed out"
    );
    r.fake.missing("curl");
    assert!(
        r.src
            .fetch()
            .unwrap_err()
            .starts_with("usage request failed: ")
    );
    assert_eq!(scratch_files(&r), 0);
}

#[test]
fn long_curl_error_is_cut_and_the_token_blanked() {
    let r = rig(false);
    std::fs::write(r.dir.path().join("creds.json"), login(NOW + 1000)).unwrap();
    let long = format!("{TOKEN} {}", "x".repeat(500));
    r.fake.on("curl", CmdOutput::fail(1, long));
    let e = r.src.fetch().unwrap_err();
    assert!(!e.contains(TOKEN));
    assert!(e.chars().count() <= "usage request failed: ".len() + ERR_MAX);
}

#[test]
fn token_never_in_argv_and_header_file_is_private_and_removed() {
    let r = rig(true);
    r.fake.on("security", CmdOutput::ok(login(NOW + 1000)));
    let seen = Arc::new(Mutex::new(None::<(String, u32)>));
    let s = seen.clone();
    r.fake.on_fn("curl", move |spec| {
        let arg = spec.args.iter().find_map(|a| a.to_str()?.strip_prefix('@'));
        let path = arg.expect("header file arg");
        let text = std::fs::read_to_string(path).unwrap();
        let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        *s.lock().unwrap() = Some((text, mode));
        CmdOutput::fail(7, "boom")
    });
    let e = r.src.fetch().unwrap_err();
    assert!(!e.contains(TOKEN));
    let (text, mode) = seen.lock().unwrap().clone().unwrap();
    assert_eq!(
        text,
        format!("Authorization: Bearer {TOKEN}\nanthropic-beta: oauth-2025-04-20\n")
    );
    assert_eq!(mode, 0o600);
    assert_eq!(scratch_files(&r), 0, "header file left behind");
    for spec in r.fake.specs() {
        assert!(!spec.line().contains(TOKEN));
        assert!(
            spec.env
                .iter()
                .all(|(_, v)| !v.to_string_lossy().contains(TOKEN))
        );
    }
}

#[test]
fn from_process_uses_the_config_dir_and_the_clock() {
    let u = ClaudeUsage::from_process(Arc::new(FakeCmd::new()), PathBuf::from("s"));
    assert_eq!(u.keychain, cfg!(target_os = "macos"));
    assert!(u.creds_file.unwrap().ends_with(".credentials.json"));
    assert!((u.now_ms)() > 1_700_000_000_000);
}

#[test]
fn fake_usage_counts_and_changes_its_answer() {
    let f = FakeUsage::new(Ok("{}".into()));
    assert_eq!(f.fetch().unwrap(), "{}");
    f.set(Err("down".into()));
    assert_eq!(f.fetch().unwrap_err(), "down");
    assert_eq!(f.calls(), 2);
}
