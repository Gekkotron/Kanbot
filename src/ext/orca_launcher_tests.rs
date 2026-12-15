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

fn orca(fake: &FakeCmd) -> Orca<'_> {
    Orca::new(fake, Path::new(BIN))
}

fn failed(code: i32, stdout: String) -> CmdOutput {
    CmdOutput {
        code: Some(code),
        stdout,
        ..CmdOutput::default()
    }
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

#[test]
fn a_fresh_launch_lists_the_worktree_then_starts_claude_there() {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} agent list"),
        CmdOutput::ok(r#"{"ok":true,"result":{"agents":[]}}"#),
    );
    fake.on(
        &format!("{BIN} agent launch"),
        CmdOutput::ok(sample("agent-launch-chat.json")),
    );
    let run = orca(&fake)
        .launch(
            "/srv/wt/kb-t-1-x",
            Provider::Claude,
            None,
            "T-1 x",
            "the brief",
        )
        .unwrap();
    assert_eq!(
        run.target.as_deref(),
        Some("4cffa211-b410-4c90-ab8e-e61f3f96a453")
    );
    assert_eq!(
        fake.calls(),
        [
            format!("{BIN} agent list --worktree path:/srv/wt/kb-t-1-x --json"),
            format!(
                "{BIN} agent launch --agent claude --worktree path:/srv/wt/kb-t-1-x \
                 --prompt the brief --json"
            ),
        ]
    );
}

#[test]
fn a_model_is_mapped_to_an_id_of_orcas_catalog() {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} agent models"),
        CmdOutput::ok(sample("agent-models.json")),
    );
    fake.on(
        &format!("{BIN} agent list"),
        failed(1, sample("error-selector-not-found.json")),
    );
    fake.on(
        &format!("{BIN} agent launch"),
        CmdOutput::ok(sample("agent-launch-terminal.json")),
    );
    let run = orca(&fake)
        .launch("/wt/a", Provider::Claude, Some("opus"), "T-1 x", "go")
        .unwrap();
    // The live catalog lists the aliases (`opus`) beside the full ids: an alias is kept.
    assert_eq!(run.target, None);
    assert_eq!(
        fake.calls()[1..],
        [
            format!("{BIN} agent models --agent claude --json"),
            format!(
                "{BIN} agent launch --agent claude --worktree path:/wt/a --model opus \
                 --prompt go --json"
            ),
        ]
    );
}

#[test]
fn a_relaunch_next_to_a_terminal_claude_agent_closes_its_terminals_first() {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} agent list"),
        CmdOutput::ok(sample("agent-list.json")),
    );
    fake.on(
        &format!("{BIN} terminal close"),
        CmdOutput::ok(sample("terminal-close.json")),
    );
    fake.on(
        &format!("{BIN} agent launch"),
        CmdOutput::ok(sample("agent-launch-terminal.json")),
    );
    orca(&fake)
        .launch("/srv/wt/kb-t-1-x", Provider::Claude, None, "T-1 x", "again")
        .unwrap();
    assert_eq!(
        fake.calls()[1],
        format!("{BIN} terminal close --worktree path:/srv/wt/kb-t-1-x --all --json")
    );
    assert!(fake.calls()[2].starts_with(&format!("{BIN} agent launch")));
}

#[test]
fn a_launch_whose_reply_was_lost_is_a_timeout_never_tried_again() {
    let lost = r#"{"id":"local","ok":false,"error":{"code":"runtime_timeout",
        "message":"No reply in time.","data":{"requestSent":true}}}"#;
    let unsent = r#"{"id":"local","ok":false,"error":{"code":"runtime_timeout",
        "message":"No reply in time.","data":{"requestSent":false}}}"#;
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} agent list"),
        CmdOutput::ok(r#"{"ok":true,"result":{"agents":[]}}"#),
    );
    fake.once(&format!("{BIN} agent launch"), failed(1, lost.into()));
    fake.once(&format!("{BIN} agent launch"), failed(1, unsent.into()));
    let o = orca(&fake);
    let e = o
        .launch("/wt", Provider::Claude, None, "T-1 x", "go")
        .unwrap_err();
    assert_eq!(
        e,
        "orca agent launch failed (1): [runtime_timeout] No reply in time. (sent)"
    );
    assert!(se::is_timeout(&e));
    let e = o
        .launch("/wt", Provider::Claude, None, "T-1 x", "go")
        .unwrap_err();
    assert!(!se::is_timeout(&e) && se::is_transient(&e), "{e}");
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
        failed(1, lost_with_operation().into()),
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
        failed(1, lost_with_operation().into()),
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
