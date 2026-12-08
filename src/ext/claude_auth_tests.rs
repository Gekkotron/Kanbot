use std::fs;

use super::*;
use crate::ext::{CmdOutput, FakeCmd};

fn exe(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "#!/bin/sh\n").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn lookup(claude_bin: Option<&Path>, home: Option<&Path>, path: &str) -> Lookup {
    Lookup {
        claude_bin: claude_bin.map(|p| p.to_string_lossy().into_owned()),
        home: home.map(Path::to_path_buf),
        path: path.into(),
    }
}

#[test]
fn claude_bin_wins_when_it_is_an_executable_file() {
    let d = tempfile::tempdir().unwrap();
    let bin = d.path().join("mine/claude");
    exe(&bin);
    let fake = FakeCmd::new();
    let l = lookup(Some(&bin), Some(d.path()), "/bin");
    assert_eq!(find_bin(&fake, &l), Some(bin));
    assert!(fake.calls().is_empty());
}

#[test]
fn a_claude_bin_that_is_not_executable_is_skipped() {
    let d = tempfile::tempdir().unwrap();
    let plain = d.path().join("claude");
    fs::write(&plain, "x").unwrap();
    fs::set_permissions(&plain, fs::Permissions::from_mode(0o644)).unwrap();
    let fake = FakeCmd::new();
    let l = lookup(Some(&plain), Some(d.path()), "/bin");
    assert_eq!(find_bin(&fake, &l), None);
    // The search went on (and `which` found nothing: the fake does not know it).
    assert_eq!(fake.calls(), ["which claude"]);
}

#[test]
fn the_path_is_widened_with_the_usual_install_directories() {
    let d = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    fake.on("which claude", CmdOutput::ok("/opt/homebrew/bin/claude\n"));
    let l = lookup(None, Some(d.path()), "/usr/bin:/bin");
    assert_eq!(
        find_bin(&fake, &l),
        Some(PathBuf::from("/opt/homebrew/bin/claude"))
    );
    let path = fake.specs()[0].env[0].1.to_string_lossy().into_owned();
    assert_eq!(
        path,
        format!(
            "{0}/.local/bin:{0}/.npm-global/bin:/opt/homebrew/bin:/usr/bin:/bin",
            d.path().display()
        )
    );
}

#[test]
fn local_bin_is_found_without_asking_which() {
    let d = tempfile::tempdir().unwrap();
    let local = d.path().join(".local/bin/claude");
    exe(&local);
    let fake = FakeCmd::new();
    assert_eq!(
        find_bin(&fake, &lookup(None, Some(d.path()), "")),
        Some(local)
    );
    assert!(fake.calls().is_empty());
}

fn status(out: CmdOutput) -> (Value, Vec<String>) {
    let fake = FakeCmd::new();
    fake.on("/opt/claude auth status", out);
    let v = auth_status(&fake, Path::new("/opt/claude"));
    (v, fake.calls())
}

#[test]
fn status_reads_the_json_the_cli_prints() {
    let (v, calls) = status(CmdOutput::ok(
        r#"{"loggedIn": true, "authMethod": "claude.ai", "apiProvider": "firstParty", "x": 1}"#,
    ));
    assert_eq!(calls, ["/opt/claude auth status"]);
    assert_eq!(
        v,
        json!({"available": true, "loggedIn": true, "authMethod": "claude.ai",
               "apiProvider": "firstParty", "binary": "/opt/claude"})
    );
    let keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        [
            "available",
            "loggedIn",
            "authMethod",
            "apiProvider",
            "binary"
        ]
    );
}

#[test]
fn status_defaults_and_truthiness() {
    let (v, _) = status(CmdOutput::ok("  {}\n"));
    assert_eq!(v["loggedIn"], false);
    assert_eq!(v["authMethod"], Value::Null);
    assert_eq!(v["apiProvider"], Value::Null);
    let (v, _) = status(CmdOutput::ok(r#"{"loggedIn": "yes"}"#));
    assert_eq!(v["loggedIn"], true);
    let (v, _) = status(CmdOutput::ok(r#"{"loggedIn": 0}"#));
    assert_eq!(v["loggedIn"], false);
}

#[test]
fn status_timeout_and_unparseable_shapes() {
    let (v, _) = status(CmdOutput {
        timed_out: true,
        ..CmdOutput::default()
    });
    assert_eq!(
        v,
        json!({"available": true, "loggedIn": false, "reason": "timeout"})
    );
    let long = "x".repeat(300);
    let (v, _) = status(CmdOutput::ok(format!("  {long}  ")));
    assert_eq!(v["reason"], "unparseable");
    assert_eq!(v["loggedIn"], false);
    assert_eq!(v["raw"].as_str().unwrap().len(), 200);
    let (v, _) = status(CmdOutput::ok("[1, 2]"));
    assert_eq!(v["raw"], "[1, 2]");
    let (v, _) = status(CmdOutput::ok(""));
    assert_eq!(v["raw"], "");
}

#[test]
fn status_survives_a_binary_that_cannot_start() {
    let fake = FakeCmd::new();
    fake.missing("/opt/claude");
    let v = auth_status(&fake, Path::new("/opt/claude"));
    assert_eq!(v["reason"], "unparseable");
    assert_eq!(v["available"], true);
}

#[test]
fn status_has_a_ten_second_timeout() {
    let fake = FakeCmd::new();
    fake.on("/opt/claude", CmdOutput::ok("{}"));
    auth_status(&fake, Path::new("/opt/claude"));
    assert_eq!(fake.specs()[0].timeout, Some(Duration::from_secs(10)));
}

#[test]
fn login_starts_a_detached_command() {
    let fake = FakeCmd::new();
    let pid = auth_login(&fake, Path::new("/opt/claude"), Path::new("/dev/null")).unwrap();
    assert!(pid >= 4000);
    assert_eq!(fake.calls(), ["/opt/claude auth login --claudeai"]);
    fake.missing("/opt/claude");
    assert!(auth_login(&fake, Path::new("/opt/claude"), Path::new("/dev/null")).is_err());
}
