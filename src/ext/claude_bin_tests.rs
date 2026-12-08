use std::fs;

use super::*;
use crate::ext::{CmdOutput, FakeCmd};

fn exe(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "#!/bin/sh\n").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn plain(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "x").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
}

#[test]
fn claude_bin_wins_when_executable() {
    let d = tempfile::tempdir().unwrap();
    let bin = d.path().join("mine/claude");
    exe(&bin);
    exe(&d.path().join("home/.local/bin/claude"));
    let s = ClaudeSearch {
        env_bin: Some(bin.clone()),
        home: Some(d.path().join("home")),
        ..ClaudeSearch::default()
    };
    assert_eq!(s.resolve(), Some(bin));
}

#[test]
fn a_non_executable_claude_bin_is_skipped() {
    let d = tempfile::tempdir().unwrap();
    let bin = d.path().join("mine/claude");
    plain(&bin);
    let local = d.path().join("home/.local/bin/claude");
    exe(&local);
    let s = ClaudeSearch {
        env_bin: Some(bin),
        home: Some(d.path().join("home")),
        ..ClaudeSearch::default()
    };
    assert_eq!(s.resolve(), Some(local));
    let missing = ClaudeSearch {
        env_bin: Some(d.path().join("nope")),
        ..ClaudeSearch::default()
    };
    assert_eq!(missing.resolve(), None);
}

#[test]
fn well_known_directories_come_before_path() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    let npm = home.join(".npm-global/bin/claude");
    let on_path = d.path().join("bin/claude");
    exe(&npm);
    exe(&on_path);
    let s = ClaudeSearch {
        home: Some(home.clone()),
        path: Some(format!(":{}", d.path().join("bin").display())),
        ..ClaudeSearch::default()
    };
    assert_eq!(s.resolve(), Some(npm));
    let only_path = ClaudeSearch {
        path: Some(format!("/nonexistent::{}", d.path().join("bin").display())),
        ..ClaudeSearch::default()
    };
    assert_eq!(only_path.resolve(), Some(on_path));
}

#[test]
fn the_newest_macos_bundle_is_the_last_resort() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    let root = home.join(MAC_BUNDLE_DIR);
    let old = root.join("1.0.9/claude.app/Contents/MacOS/claude");
    let new = root.join("1.2.0/claude.app/Contents/MacOS/claude");
    exe(&old);
    exe(&new);
    let mut s = ClaudeSearch {
        home: Some(home),
        mac_bundle: true,
        ..ClaudeSearch::default()
    };
    assert_eq!(s.resolve(), Some(new.clone()));
    s.mac_bundle = false;
    assert_eq!(s.resolve(), None);
    // A newer bundle without a binary is passed over.
    fs::create_dir_all(root.join("9.9.9")).unwrap();
    s.mac_bundle = true;
    assert_eq!(s.resolve(), Some(new));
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
