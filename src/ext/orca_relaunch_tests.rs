//! Orca relaunch tests: closing the old agent's terminal before a new session starts.

use super::*;

/// A fake Orca whose worktree runs a terminal Claude agent, a Codex agent and a shell.
fn relaunch_fake(terminals: CmdOutput) -> FakeCmd {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} agent list"),
        CmdOutput::ok(sample("agent-list-mixed.json")),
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
        .launch("/srv/wt/kb-t-1-x", Provider::Claude, None, "T-1 x", "again")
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
        .launch("/srv/wt/kb-t-1-x", Provider::Claude, None, "T-1 x", "again")
        .unwrap();
    let calls = fake.calls();
    assert!(
        !calls.iter().any(|c| c.contains("terminal close")),
        "{calls:?}"
    );
    assert!(calls[2].starts_with(&format!("{BIN} agent launch")));
}

const CLOSE_ALL: &str = "terminal close --worktree path:/srv/wt/kb-t-1-x --all --json";

fn closed_all() -> CmdOutput {
    CmdOutput::ok(r#"{"ok":true,"result":{"closed":3,"stopped":3}}"#)
}

#[test]
fn an_orphaned_old_terminal_is_found_by_its_recorded_pane_key() {
    let fake = relaunch_fake(CmdOutput::ok(
        r#"{"ok":true,"result":{"terminals":[
          {"handle":"term_orphan","tabId":"pty:p-1","leafId":"pty:p-1","orphaned":true,
           "recordedPaneKey":"tab-1:11111111-1111-4111-8111-111111111111"},
          {"handle":"term_shell","tabId":"tab-5","leafId":"55555555-5555-4555-8555-555555555555"}
        ],"truncated":false}}"#,
    ));
    fake.on(
        &format!("{BIN} terminal close"),
        CmdOutput::ok(sample("terminal-close.json")),
    );
    Orca::new(&fake, Path::new(BIN))
        .launch("/srv/wt/kb-t-1-x", Provider::Claude, None, "T-1 x", "again")
        .unwrap();
    let calls = fake.calls();
    assert_eq!(
        calls[2],
        format!("{BIN} terminal close --terminal term_orphan --json")
    );
    assert!(!calls.iter().any(|c| c.contains("--all")), "{calls:?}");
}

#[test]
fn an_old_agent_matching_no_terminal_closes_the_whole_worktree() {
    // The old Claude agent's leaf names none of these, yet one of them may still run it.
    let fake = relaunch_fake(CmdOutput::ok(
        r#"{"ok":true,"result":{"terminals":[
          {"handle":"term_x","tabId":"pty:p-2","leafId":"pty:p-2","orphaned":true}
        ],"truncated":false}}"#,
    ));
    fake.on(&format!("{BIN} terminal close"), closed_all());
    Orca::new(&fake, Path::new(BIN))
        .launch("/srv/wt/kb-t-1-x", Provider::Claude, None, "T-1 x", "again")
        .unwrap();
    let calls = fake.calls();
    assert_eq!(calls[2], format!("{BIN} {CLOSE_ALL}"));
    assert!(calls[3].starts_with(&format!("{BIN} agent launch")));
}

#[test]
fn an_old_agent_without_a_pane_key_closes_the_whole_worktree() {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} agent list"),
        CmdOutput::ok(
            r#"{"ok":true,"result":{"agents":[{"orcaSessionId":"s-1","kind":"terminal",
            "agent":"claude","state":"done","paneKey":"malformed"}]}}"#,
        ),
    );
    fake.on(
        &format!("{BIN} terminal list"),
        CmdOutput::ok(sample("terminal-list.json")),
    );
    fake.on(&format!("{BIN} terminal close"), closed_all());
    fake.on(
        &format!("{BIN} agent launch"),
        CmdOutput::ok(sample("agent-launch-terminal.json")),
    );
    Orca::new(&fake, Path::new(BIN))
        .launch("/srv/wt/kb-t-1-x", Provider::Claude, None, "T-1 x", "again")
        .unwrap();
    let calls = fake.calls();
    assert_eq!(calls[2], format!("{BIN} {CLOSE_ALL}"));
    assert!(calls[3].starts_with(&format!("{BIN} agent launch")));
}

#[test]
fn a_pinned_old_terminal_closes_the_whole_worktree() {
    let fake = relaunch_fake(CmdOutput::ok(sample("terminal-list.json")));
    fake.once(
        &format!("{BIN} terminal close --terminal"),
        failed(
            1,
            r#"{"ok":false,"error":{"code":"terminal_tab_pinned","message":"pinned"}}"#,
        ),
    );
    fake.on(&format!("{BIN} {CLOSE_ALL}"), closed_all());
    Orca::new(&fake, Path::new(BIN))
        .launch("/srv/wt/kb-t-1-x", Provider::Claude, None, "T-1 x", "again")
        .unwrap();
    let calls = fake.calls();
    assert_eq!(
        calls[2..4],
        [
            format!("{BIN} terminal close --terminal term_claude --json"),
            format!("{BIN} {CLOSE_ALL}"),
        ]
    );
    assert!(calls[4].starts_with(&format!("{BIN} agent launch")));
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
        .launch("/srv/wt/kb-t-1-x", Provider::Claude, None, "T-1 x", "again")
        .unwrap();
    assert!(fake.calls()[3].starts_with(&format!("{BIN} agent launch")));
}

#[test]
fn a_truncated_terminal_list_closes_the_whole_worktree() {
    // Every listed row is the old agent's; another of its panes may run past Orca's 1000th row.
    let fake = relaunch_fake(CmdOutput::ok(
        r#"{"ok":true,"result":{"terminals":[
          {"handle":"term_claude","tabId":"tab-1","leafId":"11111111-1111-4111-8111-111111111111"}
        ],"totalCount":1001,"truncated":true}}"#,
    ));
    fake.on(&format!("{BIN} terminal close"), closed_all());
    Orca::new(&fake, Path::new(BIN))
        .launch("/srv/wt/kb-t-1-x", Provider::Claude, None, "T-1 x", "again")
        .unwrap();
    let calls = fake.calls();
    assert_eq!(
        calls[1..3],
        [
            format!("{BIN} terminal list --worktree path:/srv/wt/kb-t-1-x --limit 1000 --json"),
            format!("{BIN} {CLOSE_ALL}"),
        ]
    );
    assert!(calls[3].starts_with(&format!("{BIN} agent launch")));
    // Nothing is closed one pane at a time off a partial list.
    assert!(
        !calls.iter().any(|c| c.contains("--terminal ")),
        "{calls:?}"
    );
}
