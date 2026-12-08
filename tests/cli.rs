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

#[test]
fn unbuilt_subcommand_fails_loudly() {
    kanbot()
        .arg("serve")
        .assert()
        .code(2)
        .stderr(predicate::str::contains("kanbot serve: not built yet"));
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

#[test]
fn review_rejects_unknown_mode() {
    kanbot()
        .args(["review", "T-001", "later"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("button"));
}

#[test]
fn service_install_accepts_repeated_env() {
    kanbot()
        .args(["service", "install", "--env", "A=1", "--env", "B=2"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("kanbot service: not built yet"));
}
