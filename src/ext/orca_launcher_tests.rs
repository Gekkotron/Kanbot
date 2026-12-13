use super::*;
use crate::domain::provider::Provider;
use crate::ext::{CmdOutput, FakeCmd, se};

const BIN: &str = "/Applications/Orca.app/bin/orca";

fn killed() -> CmdOutput {
    CmdOutput {
        code: None,
        timed_out: true,
        ..CmdOutput::default()
    }
}

fn sample(name: &str) -> String {
    let path = format!(
        "{}/src/ext/testdata/orca/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

#[test]
fn a_killed_agent_list_is_tried_again_not_adopted() {
    let fake = FakeCmd::new();
    fake.on(&format!("{BIN} agent list"), killed());
    let e = Orca::new(&fake, Path::new(BIN))
        .launch("/wt", Provider::Claude, None, "T-1 x", "go")
        .unwrap_err();
    assert!(!se::is_timeout(&e) && se::is_transient(&e), "{e}");
    assert!(
        !fake.calls().iter().any(|c| c.contains("agent launch")),
        "{:?}",
        fake.calls()
    );
}

#[test]
fn a_killed_terminal_close_is_tried_again_not_adopted() {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} agent list"),
        CmdOutput::ok(sample("agent-list.json")),
    );
    fake.on(&format!("{BIN} terminal close"), killed());
    let e = Orca::new(&fake, Path::new(BIN))
        .launch("/srv/wt/kb-t-1-x", Provider::Claude, None, "T-1 x", "again")
        .unwrap_err();
    assert!(!se::is_timeout(&e) && se::is_transient(&e), "{e}");
    assert!(
        !fake.calls().iter().any(|c| c.contains("agent launch")),
        "{:?}",
        fake.calls()
    );
}

#[test]
fn a_killed_agent_launch_stays_a_timeout() {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} agent list"),
        CmdOutput::ok(r#"{"ok":true,"result":{"agents":[]}}"#),
    );
    fake.on(&format!("{BIN} agent launch"), killed());
    let e = Orca::new(&fake, Path::new(BIN))
        .launch("/wt", Provider::Claude, None, "T-1 x", "go")
        .unwrap_err();
    assert_eq!(e, "orca agent launch failed (signal): timed out");
    assert!(se::is_timeout(&e));
}

#[test]
fn a_codex_worker_launches_the_codex_agent_on_its_catalog() {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} agent models"),
        CmdOutput::ok(sample("agent-models.json")),
    );
    fake.on(
        &format!("{BIN} agent list"),
        CmdOutput {
            code: Some(1),
            stdout: sample("error-selector-not-found.json"),
            ..CmdOutput::default()
        },
    );
    fake.on(
        &format!("{BIN} agent launch"),
        CmdOutput::ok(sample("agent-launch-terminal.json")),
    );
    Orca::new(&fake, Path::new(BIN))
        .launch("/wt/a", Provider::Codex, Some("x"), "T-1 x", "go")
        .unwrap();
    let calls = fake.calls();
    assert_eq!(calls[1], format!("{BIN} agent models --agent codex --json"));
    assert!(
        calls[2].starts_with(&format!(
            "{BIN} agent launch --agent codex --worktree path:/wt/a "
        )),
        "{}",
        calls[2]
    );
}
