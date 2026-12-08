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
        .arg("doctor")
        .assert()
        .code(2)
        .stderr(predicate::str::contains("kanbot doctor: not built yet"));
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
