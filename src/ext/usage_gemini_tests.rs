use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::*;
use crate::ext::cmd::CmdOutput;
use crate::ext::fake::FakeCmd;

const TOKEN: &str = "ya29.gemini-access-SECRET";
const NOW: i64 = 1_765_000_000_000;
const BASE: &str = "https://cloudcode-pa.googleapis.com/v1internal";
const QUOTA: &str = include_str!("../domain/fixtures/usage/gemini_quota.json");

fn now() -> i64 {
    NOW
}

fn no_env(_: &str) -> Option<String> {
    None
}

struct Rig {
    fake: Arc<FakeCmd>,
    dir: tempfile::TempDir,
    src: GeminiUsage,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeCmd::new());
    let src = GeminiUsage {
        cmd: fake.clone(),
        creds_file: Some(dir.path().join("oauth_creds.json")),
        settings_file: Some(dir.path().join("settings.json")),
        scratch: dir.path().join("scratch"),
        model: Mutex::new(Some("gemini-2.5-pro".into())),
        env: no_env,
        now_ms: now,
        project: Mutex::new(None),
    };
    Rig { fake, dir, src }
}

fn creds(r: &Rig, expiry: i64) {
    std::fs::write(
        r.dir.path().join("oauth_creds.json"),
        format!(
            r#"{{"access_token":"{TOKEN}","refresh_token":"r","token_type":"Bearer","expiry_date":{expiry}}}"#
        ),
    )
    .unwrap();
}

fn settings(r: &Rig, text: &str) {
    std::fs::write(r.dir.path().join("settings.json"), text).unwrap();
}

fn scratch_files(r: &Rig) -> usize {
    std::fs::read_dir(r.dir.path().join("scratch"))
        .map(|d| d.count())
        .unwrap_or(0)
}

fn quota_ok() -> CmdOutput {
    CmdOutput::ok(format!("{}\n200", QUOTA.trim()))
}

fn load_ok(project: &str) -> CmdOutput {
    CmdOutput::ok(format!(
        "{{\"cloudaicompanionProject\":\"{project}\"}}\n200"
    ))
}

fn env_project() -> fn(&str) -> Option<String> {
    |k| (k == "GOOGLE_CLOUD_PROJECT").then(|| "my-proj".to_string())
}

#[test]
fn missing_login() {
    let r = rig();
    assert_eq!(
        r.src.fetch().unwrap_err(),
        "no Gemini login found: log in with gemini"
    );
    std::fs::write(r.dir.path().join("oauth_creds.json"), "junk").unwrap();
    assert!(r.src.fetch().unwrap_err().starts_with("no Gemini login"));
    std::fs::write(
        r.dir.path().join("oauth_creds.json"),
        r#"{"access_token":""}"#,
    )
    .unwrap();
    assert!(r.src.fetch().unwrap_err().starts_with("no Gemini login"));
    assert!(r.fake.specs().is_empty());
}

#[test]
fn expired_login_makes_no_request() {
    let r = rig();
    creds(&r, NOW);
    assert_eq!(
        r.src.fetch().unwrap_err(),
        "the Gemini login has expired; it renews the next time gemini runs"
    );
    assert!(r.fake.specs().is_empty());
}

#[test]
fn other_auth_types_have_no_quota() {
    for kind in [
        "gemini-api-key",
        "vertex-ai",
        "gateway",
        "compute-default-credentials",
    ] {
        let r = rig();
        creds(&r, NOW + 1000);
        settings(
            &r,
            &format!(r#"{{"security":{{"auth":{{"selectedType":"{kind}"}}}}}}"#),
        );
        assert_eq!(
            r.src.fetch().unwrap_err(),
            "Gemini uses an API key: no quota to read",
            "{kind}"
        );
        assert!(r.fake.specs().is_empty());
    }
}

#[test]
fn oauth_or_missing_type_reads_the_quota() {
    for text in [
        None,
        Some(r#"{"security":{"auth":{"selectedType":"oauth-personal"}}}"#),
        Some("not json"),
    ] {
        let mut r = rig();
        r.src.env = env_project();
        creds(&r, NOW + 1000);
        if let Some(t) = text {
            settings(&r, t);
        }
        r.fake.on("curl", quota_ok());
        assert_eq!(r.src.fetch().unwrap(), QUOTA.trim());
    }
}

#[test]
fn env_project_one_post_with_a_private_header_file() {
    let mut r = rig();
    r.src.env = env_project();
    creds(&r, NOW + 1000);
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
        quota_ok()
    });
    r.src.fetch().unwrap();
    let specs = r.fake.specs();
    assert_eq!(specs.len(), 1);
    let line = specs[0].line();
    assert!(line.starts_with("curl -sS --max-time 15 -H @"), "{line}");
    assert!(
        line.contains(r#" -X POST --data {"project":"my-proj"} -w "#),
        "{line}"
    );
    assert!(
        line.ends_with(&format!("{BASE}:retrieveUserQuota")),
        "{line}"
    );
    assert!(!line.contains(TOKEN));
    let (text, mode) = seen.lock().unwrap().clone().unwrap();
    assert_eq!(
        text,
        format!(
            "Authorization: Bearer {TOKEN}\nContent-Type: application/json\nUser-Agent: GeminiCLI\n"
        )
    );
    assert_eq!(mode, 0o600);
    assert_eq!(scratch_files(&r), 0);
}

#[test]
fn all_digit_env_project_is_ignored_then_the_second_name_is_tried() {
    let mut r = rig();
    r.src.env = |k| match k {
        "GOOGLE_CLOUD_PROJECT" => Some("123456".into()),
        "GOOGLE_CLOUD_PROJECT_ID" => Some("proj-b".into()),
        _ => None,
    };
    creds(&r, NOW + 1000);
    r.fake.on("curl", quota_ok());
    r.src.fetch().unwrap();
    assert!(r.fake.calls()[0].contains(r#"{"project":"proj-b"}"#));
    let mut r = rig();
    r.src.env = |_| Some("42".into());
    creds(&r, NOW + 1000);
    r.fake.once("curl", load_ok("from-api"));
    r.fake.on("curl", quota_ok());
    r.src.fetch().unwrap();
    assert!(r.fake.calls()[0].ends_with("v1internal:loadCodeAssist"));
}

#[test]
fn project_is_discovered_once_and_cached() {
    let r = rig();
    creds(&r, NOW + 1000);
    r.fake.once("curl", load_ok("disc-proj"));
    r.fake.on("curl", quota_ok());
    r.src.fetch().unwrap();
    r.src.fetch().unwrap();
    let calls = r.fake.calls();
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert!(calls[0].ends_with(&format!("{BASE}:loadCodeAssist")));
    assert!(calls[0].contains(
        r#"--data {"metadata":{"ideType":"IDE_UNSPECIFIED","platform":"PLATFORM_UNSPECIFIED","pluginType":"GEMINI"}}"#
    ));
    assert!(calls[1].contains(r#"{"project":"disc-proj"}"#));
    assert!(calls[2].contains(r#"{"project":"disc-proj"}"#));
    assert!(calls.iter().all(|c| !c.contains(TOKEN)));
    assert_eq!(scratch_files(&r), 0);
}

#[test]
fn no_project_is_an_error() {
    let r = rig();
    creds(&r, NOW + 1000);
    r.fake.on("curl", CmdOutput::ok("{}\n200"));
    assert_eq!(
        r.src.fetch().unwrap_err(),
        "no Gemini Code Assist project found: run gemini once"
    );
}

#[test]
fn failures_never_show_the_token() {
    let mut r = rig();
    r.src.env = env_project();
    creds(&r, NOW + 1000);
    r.fake.once(
        "curl",
        CmdOutput::ok(format!(
            "{{\"error\":{{\"message\":\"nope {TOKEN}\"}}}}\n403"
        )),
    );
    assert_eq!(
        r.src.fetch().unwrap_err(),
        "usage request failed: HTTP 403: nope [redacted]"
    );
    r.fake
        .once("curl", CmdOutput::fail(7, format!("{TOKEN} refused")));
    assert!(!r.src.fetch().unwrap_err().contains(TOKEN));
    assert_eq!(scratch_files(&r), 0);
}

#[test]
fn parse_uses_the_model() {
    let r = rig();
    r.src.set_model(Some("gemini-2.5-flash"));
    let d = r.src.parse(QUOTA).unwrap().day.unwrap();
    assert!((d.pct - 90.0).abs() < 1e-9);
    // Emptied in the settings: the default model's bucket again, no restart.
    r.src.set_model(None);
    let d = r.src.parse(QUOTA).unwrap().day.unwrap();
    assert!((d.pct - 90.0).abs() > 1e-9);
}

#[test]
fn from_process_resolves_the_gemini_files() {
    let u = GeminiUsage::from_process(Arc::new(FakeCmd::new()), PathBuf::from("s"), None);
    assert!(u.creds_file.unwrap().ends_with(".gemini/oauth_creds.json"));
    assert!(u.settings_file.unwrap().ends_with(".gemini/settings.json"));
    assert!((u.now_ms)() > 1_700_000_000_000);
}

#[test]
fn oversized_login_files_are_malformed() {
    let r = rig();
    let pad = " ".repeat(crate::ext::usage::JSON_MAX as usize);
    std::fs::write(
        r.dir.path().join("oauth_creds.json"),
        format!(r#"{{"access_token":"{TOKEN}"}}{pad}"#),
    )
    .unwrap();
    assert!(r.src.fetch().unwrap_err().starts_with("no Gemini login"));
    let r = rig();
    creds(&r, NOW + 1000);
    settings(
        &r,
        &format!(r#"{{"security":{{"auth":{{"selectedType":"vertex-ai"}}}}}}{pad}"#),
    );
    r.fake.once("curl", load_ok("p"));
    r.fake.on("curl", quota_ok());
    assert!(
        r.src.fetch().is_ok(),
        "an oversized settings file is ignored"
    );
}
