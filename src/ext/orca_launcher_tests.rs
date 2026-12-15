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
        CmdOutput::ok(sample("agent-list-mixed.json")),
    );
    fake.on(
        &format!("{BIN} terminal list"),
        CmdOutput::ok(sample("terminal-list.json")),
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

const NO_AGENTS: &str = r#"{"ok":true,"result":{"agents":[]}}"#;

fn lost_with_operation() -> &'static str {
    r#"{"ok":false,"error":{"code":"agent_session_operation_unknown","message":"lost",
        "data":{"operationId":"op-9","retrySafe":true,"launchOutcome":"unknown"}}}"#
}

fn launched() -> &'static str {
    r#"{"ok":true,"result":{"worktreeId":"r::/wt","outcome":{"kind":"structured","sessionId":"chat-7"}}}"#
}

#[test]
fn a_lost_launch_reply_is_replayed_with_its_operation_id() {
    let fake = FakeCmd::new();
    fake.on(&format!("{BIN} agent list"), CmdOutput::ok(NO_AGENTS));
    fake.once(
        &format!("{BIN} agent launch"),
        failed(1, lost_with_operation()),
    );
    fake.once(&format!("{BIN} agent launch"), CmdOutput::ok(launched()));
    let made = Orca::new(&fake, Path::new(BIN))
        .launch("/wt", Provider::Claude, None, "T-1 x", "go")
        .unwrap();
    assert_eq!(made.target.as_deref(), Some("chat-7"));
    let launches: Vec<_> = fake
        .calls()
        .into_iter()
        .filter(|c| c.contains("agent launch"))
        .collect();
    assert_eq!(launches.len(), 2, "{launches:?}");
    assert!(!launches[0].contains("--retry-launch"));
    assert!(launches[1].contains("--retry-launch op-9"), "{launches:?}");
}

#[test]
fn a_replay_that_fails_keeps_the_first_error_a_timeout() {
    let fake = FakeCmd::new();
    fake.on(&format!("{BIN} agent list"), CmdOutput::ok(NO_AGENTS));
    fake.on(
        &format!("{BIN} agent launch"),
        failed(1, lost_with_operation()),
    );
    let e = Orca::new(&fake, Path::new(BIN))
        .launch("/wt", Provider::Claude, None, "T-1 x", "go")
        .unwrap_err();
    assert!(se::is_timeout(&e), "{e}");
    let n = fake
        .calls()
        .iter()
        .filter(|c| c.contains("agent launch"))
        .count();
    assert_eq!(n, 2, "one replay, never a third launch");
}

#[test]
fn a_killed_launch_adopts_the_one_new_agent() {
    let fake = FakeCmd::new();
    fake.once(&format!("{BIN} agent list"), CmdOutput::ok(NO_AGENTS));
    fake.once(
        &format!("{BIN} agent list"),
        CmdOutput::ok(
            r#"{"ok":true,"result":{"agents":[{"orcaSessionId":"chat-3","kind":"chat",
            "agent":"claude","state":"working","title":null}]}}"#,
        ),
    );
    fake.on(&format!("{BIN} agent launch"), killed());
    let made = Orca::new(&fake, Path::new(BIN))
        .launch("/wt", Provider::Claude, None, "T-1 x", "go")
        .unwrap();
    assert_eq!(made.target.as_deref(), Some("chat-3"));
    assert_eq!(
        fake.calls()
            .iter()
            .filter(|c| c.contains("agent launch"))
            .count(),
        1
    );
}

#[test]
fn a_killed_launch_with_no_new_agent_stays_a_timeout() {
    let fake = FakeCmd::new();
    fake.on(&format!("{BIN} agent list"), CmdOutput::ok(NO_AGENTS));
    fake.on(&format!("{BIN} agent launch"), killed());
    let e = Orca::new(&fake, Path::new(BIN))
        .launch("/wt", Provider::Claude, None, "T-1 x", "go")
        .unwrap_err();
    assert!(se::is_timeout(&e), "{e}");
}

#[test]
fn a_killed_launch_with_two_new_agents_is_not_guessed() {
    let two = r#"{"ok":true,"result":{"agents":[
        {"orcaSessionId":"a","kind":"chat","agent":"claude","state":"working"},
        {"orcaSessionId":"b","kind":"chat","agent":"claude","state":"idle"}]}}"#;
    let fake = FakeCmd::new();
    fake.once(&format!("{BIN} agent list"), CmdOutput::ok(NO_AGENTS));
    fake.once(&format!("{BIN} agent list"), CmdOutput::ok(two));
    fake.on(&format!("{BIN} agent launch"), killed());
    let e = Orca::new(&fake, Path::new(BIN))
        .launch("/wt", Provider::Claude, None, "T-1 x", "go")
        .unwrap_err();
    assert!(se::is_timeout(&e), "{e}");
}

#[test]
fn a_killed_codex_launch_adopts_the_new_codex_agent_only() {
    let mixed = r#"{"ok":true,"result":{"agents":[
        {"orcaSessionId":"c","kind":"chat","agent":"claude","state":"working"},
        {"orcaSessionId":"x","kind":"chat","agent":"codex","state":"working"}]}}"#;
    let fake = FakeCmd::new();
    fake.once(&format!("{BIN} agent list"), CmdOutput::ok(NO_AGENTS));
    fake.once(&format!("{BIN} agent list"), CmdOutput::ok(mixed));
    fake.on(&format!("{BIN} agent launch"), killed());
    let made = Orca::new(&fake, Path::new(BIN))
        .launch("/wt", Provider::Codex, None, "T-1 x", "go")
        .unwrap();
    assert_eq!(made.target.as_deref(), Some("x"));
}
