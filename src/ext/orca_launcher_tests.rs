use super::*;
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
        .launch("/wt", None, "T-1 x", "go")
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
    fake.on(
        &format!("{BIN} terminal list"),
        CmdOutput::ok(sample("terminal-list.json")),
    );
    fake.on(&format!("{BIN} terminal close"), killed());
    let e = Orca::new(&fake, Path::new(BIN))
        .launch("/srv/wt/kb-t-1-x", None, "T-1 x", "again")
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
        .launch("/wt", None, "T-1 x", "go")
        .unwrap_err();
    assert_eq!(e, "orca agent launch failed (signal): timed out");
    assert!(se::is_timeout(&e));
}

fn failed(code: i32, stdout: &str) -> CmdOutput {
    CmdOutput {
        code: Some(code),
        stdout: stdout.into(),
        ..CmdOutput::default()
    }
}

/// A fake Orca whose worktree runs a terminal Claude agent, a Codex agent and a shell.
fn relaunch_fake(terminals: CmdOutput) -> FakeCmd {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} agent list"),
        CmdOutput::ok(sample("agent-list.json")),
    );
    fake.on(&format!("{BIN} terminal list"), terminals);
    fake.on(
        &format!("{BIN} agent launch"),
        CmdOutput::ok(sample("agent-launch-terminal.json")),
    );
    fake
}

#[test]
fn a_relaunch_closes_only_the_old_claude_agents_terminal() {
    let fake = relaunch_fake(CmdOutput::ok(sample("terminal-list.json")));
    fake.on(
        &format!("{BIN} terminal close"),
        CmdOutput::ok(sample("terminal-close.json")),
    );
    Orca::new(&fake, Path::new(BIN))
        .launch("/srv/wt/kb-t-1-x", None, "T-1 x", "again")
        .unwrap();
    let calls = fake.calls();
    assert_eq!(
        calls[1..3],
        [
            format!("{BIN} terminal list --worktree path:/srv/wt/kb-t-1-x --limit 1000 --json"),
            format!("{BIN} terminal close --terminal term_claude --json"),
        ]
    );
    assert!(calls[3].starts_with(&format!("{BIN} agent launch")));
    // The shell and the Codex agent next to it keep running.
    assert!(!calls.iter().any(|c| c.contains("--all")), "{calls:?}");
}

#[test]
fn a_relaunch_whose_old_terminal_is_gone_closes_nothing() {
    let fake = relaunch_fake(CmdOutput::ok(
        r#"{"ok":true,"result":{"terminals":[],"truncated":false}}"#,
    ));
    Orca::new(&fake, Path::new(BIN))
        .launch("/srv/wt/kb-t-1-x", None, "T-1 x", "again")
        .unwrap();
    let calls = fake.calls();
    assert!(
        !calls.iter().any(|c| c.contains("terminal close")),
        "{calls:?}"
    );
    assert!(calls[2].starts_with(&format!("{BIN} agent launch")));
}

#[test]
fn a_terminal_that_ended_meanwhile_counts_as_closed() {
    let fake = relaunch_fake(CmdOutput::ok(sample("terminal-list.json")));
    fake.on(
        &format!("{BIN} terminal close"),
        failed(
            1,
            r#"{"ok":false,"error":{"code":"terminal_handle_stale","message":"gone"}}"#,
        ),
    );
    Orca::new(&fake, Path::new(BIN))
        .launch("/srv/wt/kb-t-1-x", None, "T-1 x", "again")
        .unwrap();
    assert!(fake.calls()[3].starts_with(&format!("{BIN} agent launch")));
}

#[test]
fn the_inventory_asks_for_every_worktree_and_refuses_a_truncated_list() {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} repo list"),
        CmdOutput::ok(sample("repo-list.json")),
    );
    fake.on(
        &format!("{BIN} worktree list"),
        CmdOutput::ok(
            r#"{"ok":true,"result":{"worktrees":[{"id":"r::/a","repoId":"r","path":"/a"}],
               "totalCount":250,"truncated":true}}"#,
        ),
    );
    let e = Orca::new(&fake, Path::new(BIN))
        .inventory(Duration::from_secs(5))
        .unwrap_err();
    assert_eq!(
        e,
        "orca worktree list failed (0): [list_truncated] Orca listed 1 of 250 worktrees"
    );
    assert!(!se::is_transient(&e) && !se::is_refusal(&e), "{e}");
    assert_eq!(
        fake.calls()[1],
        format!("{BIN} worktree list --limit 100000 --json")
    );
}
