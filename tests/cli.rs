//! The command-line contract: every subcommand exists from day one, and the ones not
//! built yet fail loudly instead of pretending to work.

use assert_cmd::Command;
use predicates::prelude::*;

fn kanbot() -> Command {
    Command::cargo_bin("kanbot").expect("the kanbot binary builds")
}

#[test]
fn version_prints_name_and_version() {
    kanbot()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("kanbot 0.1.0"));
}

#[test]
fn help_lists_every_subcommand() {
    let help = kanbot()
        .arg("--help")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let help = String::from_utf8(help).expect("help is UTF-8");
    for sub in [
        "serve", "mcp", "review", "connect", "doctor", "vacuum", "service",
    ] {
        assert!(help.contains(sub), "--help does not list `{sub}`:\n{help}");
    }
}

/// `service status` reads the service file under HOME; with an empty HOME nothing is
/// installed and no service manager is called.
#[test]
fn service_status_reports_not_installed() {
    let home = tempfile::tempdir().expect("temp dir");
    kanbot()
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .args(["service", "status"])
        .assert()
        .success()
        .stdout(predicate::str::contains("not installed"));
}

/// The review refuses to start without a GitHub user, before it runs `gh` or `git`. The
/// board URL points at a closed port, so nothing real is reached.
#[test]
fn review_without_a_github_user_exits_1() {
    let dir = tempfile::tempdir().expect("temp dir");
    kanbot()
        .args(["review", "T-001", "button"])
        .env("KANBAN_DATA_DIR", dir.path())
        .env("KANBAN_URL", "http://127.0.0.1:1")
        .env_remove("KANBAN_GH_USER")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("could not comment on T-001"));
}

/// A throwaway database created by the store, so doctor and vacuum have a file to read.
fn temp_db() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("tasks.db");
    kanbot::store::Store::open(&path, kanbot::store::OpenMode::Create).expect("create db");
    (dir, path)
}

#[test]
fn doctor_prints_a_json_report() {
    let (_dir, db) = temp_db();
    let out = kanbot()
        .args(["doctor", "--db"])
        .arg(&db)
        .env_remove("KANBAN_DB")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let report: serde_json::Value = serde_json::from_slice(&out).expect("doctor prints JSON");
    assert_eq!(report["schema_version"], "14");
    assert_eq!(report["rows"]["projects"], 1);
    assert_eq!(report["problems"], serde_json::json!([]));
    assert!(String::from_utf8(out).unwrap().contains("\n  \"db\": "));
}

#[test]
fn doctor_reads_kanban_db_from_the_environment() {
    let (_dir, db) = temp_db();
    kanbot()
        .arg("doctor")
        .env("KANBAN_DB", &db)
        .assert()
        .success()
        .stdout(predicate::str::contains("\"schema_version\": \"14\""));
}

#[test]
fn doctor_on_a_missing_file_fails_without_creating_it() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("missing.db");
    kanbot()
        .args(["doctor", "--db"])
        .arg(&db)
        .assert()
        .code(1)
        .stderr(predicate::str::starts_with("database not found: "));
    assert!(!db.exists());
}

#[test]
fn vacuum_prints_sizes() {
    let (_dir, db) = temp_db();
    let out = kanbot()
        .args(["vacuum", "--db"])
        .arg(&db)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let report: serde_json::Value = serde_json::from_slice(&out).expect("vacuum prints JSON");
    assert!(report["before_mb"].is_number());
    assert!(report["after_mb"].is_number());
}

/// `review` (review only) and `fix` are modes of the same job: they reach the same start.
#[test]
fn review_accepts_the_review_and_fix_modes() {
    for mode in ["review", "fix"] {
        let dir = tempfile::tempdir().expect("temp dir");
        kanbot()
            .args(["review", "T-001", mode])
            .env("KANBAN_DATA_DIR", dir.path())
            .env("KANBAN_URL", "http://127.0.0.1:1")
            .env_remove("KANBAN_GH_USER")
            .assert()
            .code(1)
            .stderr(predicate::str::contains("could not comment on T-001"));
    }
}

#[test]
fn review_rejects_unknown_mode() {
    kanbot()
        .args(["review", "T-001", "later"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("button"));
}

/// A malformed `--env` is refused before any service file is written or manager called.
#[test]
fn service_install_rejects_a_malformed_env() {
    let home = tempfile::tempdir().expect("temp dir");
    kanbot()
        .env("HOME", home.path())
        .args(["service", "install", "--env", "A=1", "--env", "oops"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("expected KEY=VALUE"));
}

/// One JSON-RPC message per line, as an MCP client sends them over stdio.
fn rpc_lines(messages: &[serde_json::Value]) -> String {
    messages.iter().map(|m| format!("{m}\n")).collect()
}

fn replies(out: &[u8]) -> Vec<serde_json::Value> {
    String::from_utf8_lossy(out)
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

#[test]
fn mcp_answers_initialize_tools_list_and_a_tool_call_on_stdin() {
    use serde_json::json;
    let (_dir, db) = temp_db();
    let input = rpc_lines(&[
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "cli-test", "version": "0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
            "name": "kanban_board", "arguments": {}}}),
    ]);
    let out = kanbot()
        .arg("mcp")
        .env("KANBAN_DB", &db)
        .env("KANBAN_PROJECT_ID", "default")
        .env("KANBAN_URL", "http://127.0.0.1:1")
        .write_stdin(input)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let all = replies(&out);
    let by_id = |id: i64| {
        all.iter()
            .find(|r| r["id"] == id)
            .unwrap_or_else(|| panic!("no reply {id}: {all:?}"))
    };
    assert_eq!(by_id(1)["result"]["serverInfo"]["name"], "agent-kanban");
    assert_eq!(by_id(2)["result"]["tools"].as_array().unwrap().len(), 16);
    let text = by_id(3)["result"]["content"][0]["text"].as_str().unwrap();
    let envelope: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["data"]["project"]["id"], "default");
}

#[test]
fn mcp_starts_without_a_database_and_reports_it_on_use() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("missing.db");
    let input = rpc_lines(&[
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "cli-test", "version": "0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
            "name": "kanban_columns", "arguments": {}}}),
    ]);
    let out = kanbot()
        .arg("mcp")
        .env("KANBAN_DB", &db)
        .write_stdin(input)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let all = replies(&out);
    let call = all.iter().find(|r| r["id"] == 2).expect("tool reply");
    let text = call["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("kanban database not found"), "{text}");
    assert!(!db.exists());
}

#[test]
fn connect_dry_run_prints_the_result_and_writes_nothing() {
    let (dir, db) = temp_db();
    let project_dir = dir.path().join("app");
    std::fs::create_dir(&project_dir).unwrap();
    let out = kanbot()
        .arg("connect")
        .arg(&project_dir)
        .args(["--project", "default", "--dry-run", "--db"])
        .arg(&db)
        .assert()
        .success()
        .get_output()
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("connect prints JSON");
    assert_eq!(v["dry_run"], true);
    assert_eq!(v["alias"], "agent-kanban");
    assert_eq!(v["project_id"], "default");
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .starts_with("{\n  \"mcp_json\": ")
    );
    assert!(!project_dir.join(".mcp.json").exists());
    assert!(!project_dir.join("CLAUDE.md").exists());
}

#[test]
fn connect_writes_a_directory_and_says_what_to_do_next() {
    let (dir, db) = temp_db();
    let project_dir = dir.path().join("app");
    std::fs::create_dir(&project_dir).unwrap();
    kanbot()
        .arg("connect")
        .arg(&project_dir)
        .args(["--project", "default", "--db"])
        .arg(&db)
        .assert()
        .success()
        .stderr(predicate::str::contains("Next: restart Claude Code in "));
    let mcp = std::fs::read_to_string(project_dir.join(".mcp.json")).unwrap();
    let mcp: serde_json::Value = serde_json::from_str(&mcp).unwrap();
    assert_eq!(
        mcp["mcpServers"]["agent-kanban"]["args"],
        serde_json::json!(["mcp"])
    );
    assert!(project_dir.join("CLAUDE.md").exists());
}

#[test]
fn connect_to_an_unknown_project_exits_2() {
    let (dir, db) = temp_db();
    kanbot()
        .arg("connect")
        .arg(dir.path())
        .args(["--project", "nope", "--db"])
        .arg(&db)
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with(
            "error: unknown project: nope (known: default)",
        ));
}

#[test]
fn connect_user_config_is_a_dry_run_without_apply() {
    let (dir, db) = temp_db();
    let home = dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let file = home.join(".claude.json");
    let original =
        r#"{"mcpServers": {"agent-kanban": {"command": "python", "args": ["-m", "kanban_mcp"]}}}"#;
    std::fs::write(&file, original).unwrap();
    let out = kanbot()
        .args(["connect", "--user-config", "--db"])
        .arg(&db)
        .env("HOME", &home)
        .assert()
        .success()
        .stderr(predicate::str::contains("Dry run"))
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["dry_run"], true);
    assert_eq!(v["user_config"]["changed"], true);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
}
