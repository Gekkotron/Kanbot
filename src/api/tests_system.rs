//! `/api/system/*` with a fake command runner: no real `claude`, `osascript` or `zenity`.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use axum::http::StatusCode;
use serde_json::json;

use super::testutil::{Harness, keys};
use crate::ext::claude_auth::Lookup;
use crate::ext::{CmdOutput, FakeCmd};

fn exe(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A board whose `claude` is an executable in its data dir (found through `CLAUDE_BIN`),
/// or missing, and the fake that runs everything.
fn board(with_claude: bool) -> (Harness, Arc<FakeCmd>, std::path::PathBuf) {
    let mut bin = std::path::PathBuf::new();
    let mut h = Harness::with(|c| {
        bin = c.data_dir.join("bin/claude");
        exe(&bin);
        c.claude = Lookup {
            claude_bin: with_claude.then(|| bin.to_string_lossy().into_owned()),
            home: None,
            path: String::new(),
        };
    });
    let fake = Arc::new(FakeCmd::new());
    h.state = h.state.clone().with_cmd(fake.clone());
    (h, fake, bin)
}

#[tokio::test]
async fn auth_status_without_a_binary() {
    let (h, fake, _) = board(false);
    let (code, body) = h.get("/api/system/claude-auth-status").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        body,
        json!({"available": false, "reason": "claude binary not found"})
    );
    assert_eq!(fake.calls(), ["which claude"]);
}

#[tokio::test]
async fn auth_status_logged_in() {
    let (h, fake, bin) = board(true);
    fake.on(
        &format!("{} auth status", bin.display()),
        CmdOutput::ok(
            r#"{"loggedIn": true, "authMethod": "claude.ai", "apiProvider": "firstParty"}"#,
        ),
    );
    let (code, body) = h.get("/api/system/claude-auth-status").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        keys(&body),
        [
            "available",
            "loggedIn",
            "authMethod",
            "apiProvider",
            "binary"
        ]
    );
    assert_eq!(body["loggedIn"], true);
    assert_eq!(body["authMethod"], "claude.ai");
    assert_eq!(body["binary"], bin.to_string_lossy().as_ref());
}

#[tokio::test]
async fn auth_status_timeout_and_unparseable() {
    let (h, fake, bin) = board(true);
    let prefix = format!("{} auth status", bin.display());
    fake.once(
        &prefix,
        CmdOutput {
            timed_out: true,
            ..CmdOutput::default()
        },
    );
    fake.once(
        &prefix,
        CmdOutput::ok(format!("not json {}", "y".repeat(300))),
    );
    let (_, body) = h.get("/api/system/claude-auth-status").await;
    assert_eq!(
        body,
        json!({"available": true, "loggedIn": false, "reason": "timeout"})
    );
    let (code, body) = h.get("/api/system/claude-auth-status").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["reason"], "unparseable");
    assert_eq!(body["loggedIn"], false);
    assert_eq!(body["raw"].as_str().unwrap().chars().count(), 200);
}

#[tokio::test]
async fn auth_login_starts_a_detached_login_logging_into_the_data_dir() {
    let (h, fake, bin) = board(true);
    let (code, body) = h.req("POST", "/api/system/claude-auth-login", None).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(keys(&body), ["ok", "pid", "log", "note"]);
    assert_eq!(body["ok"], true);
    assert!(body["pid"].as_u64().unwrap() >= 4000);
    let log = h.state.cfg.data_dir.join("logs/claude-auth-login.log");
    assert_eq!(body["log"], log.to_string_lossy().as_ref());
    assert_eq!(
        body["note"],
        "Open the browser if it does not launch automatically and finish OAuth."
    );
    assert_eq!(
        fake.calls(),
        [format!("{} auth login --claudeai", bin.display())]
    );
}

#[tokio::test]
async fn auth_login_without_a_binary_is_a_404() {
    let (h, _, _) = board(false);
    let (code, body) = h.req("POST", "/api/system/claude-auth-login", None).await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({"detail": "claude binary not found"}));
}

fn picker_board() -> (Harness, Arc<FakeCmd>) {
    let (h, fake, _) = board(false);
    (h, fake)
}

const MACOS: bool = cfg!(target_os = "macos");
const LINUX: bool = cfg!(target_os = "linux");

#[tokio::test]
async fn pick_folder_returns_the_chosen_path_without_a_trailing_slash() {
    if !(MACOS || LINUX) {
        return;
    }
    let (h, fake) = picker_board();
    fake.on("osascript", CmdOutput::ok("/work/app/\n"));
    fake.on("zenity", CmdOutput::ok("/work/app/\n"));
    let (code, body) = h.req("POST", "/api/system/pick-folder", None).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body, json!({"path": "/work/app", "cancelled": false}));
}

#[tokio::test]
async fn pick_folder_cancelled_and_timed_out() {
    if !(MACOS || LINUX) {
        return;
    }
    let (h, fake) = picker_board();
    for prefix in ["osascript", "zenity"] {
        fake.once(prefix, CmdOutput::ok("\n"));
        fake.once(
            prefix,
            CmdOutput {
                timed_out: true,
                ..CmdOutput::default()
            },
        );
    }
    let (code, body) = h.req("POST", "/api/system/pick-folder", None).await;
    assert_eq!(
        (code, body),
        (StatusCode::OK, json!({"path": null, "cancelled": true}))
    );
    let (_, body) = h.req("POST", "/api/system/pick-folder", None).await;
    assert_eq!(
        body,
        json!({"path": null, "cancelled": true, "reason": "timeout"})
    );
}

#[tokio::test]
async fn pick_folder_on_linux_without_zenity_is_a_501() {
    if !LINUX {
        return;
    }
    let (h, fake) = picker_board();
    fake.missing("zenity");
    let (code, body) = h.req("POST", "/api/system/pick-folder", None).await;
    assert_eq!(code, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(
        body,
        json!({"detail": "Native picker requires 'zenity' on Linux. Enter the path manually or install zenity."})
    );
}

#[tokio::test]
async fn pick_file_passes_the_default_location_on_macos_and_is_a_501_elsewhere() {
    let (h, fake) = picker_board();
    fake.on("osascript", CmdOutput::ok("/work/app/PLAN.md\n"));
    let (code, body) = h
        .req(
            "POST",
            "/api/system/pick-file?default_location=/work/app",
            None,
        )
        .await;
    if MACOS {
        assert_eq!(code, StatusCode::OK);
        assert_eq!(
            body,
            json!({"path": "/work/app/PLAN.md", "cancelled": false})
        );
        let spec = &fake.specs()[0];
        assert_eq!(spec.args.last().unwrap(), "/work/app");
        let (_, body) = h.req("POST", "/api/system/pick-file", None).await;
        assert_eq!(body["path"], "/work/app/PLAN.md");
        assert_eq!(fake.specs()[1].args.len(), 2);
    } else {
        assert_eq!(code, StatusCode::NOT_IMPLEMENTED);
        assert_eq!(
            body,
            json!({"detail": "file picker currently works only on macOS — enter the path manually"})
        );
        assert!(fake.calls().is_empty());
    }
}
