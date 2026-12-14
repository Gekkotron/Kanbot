use super::*;
use crate::ext::launcher::Launcher;
use crate::ext::{CmdOutput, FakeCmd, se};
use std::time::Duration;

const BIN: &str = "/Applications/Orca.app/bin/orca";

fn sample(name: &str) -> String {
    let path = format!(
        "{}/src/ext/testdata/orca/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// `worktree rm` answers Orca gives when the removal runs on or leaves a checkout. Built from
/// Orca's runtime code: a live run only ever answered `removed: true`.
const RM_REMOVING: &str = r#"{"id":"x","ok":true,"result":{"removed":false,"removing":true}}"#;
const RM_KEPT: &str = r#"{"id":"x","ok":true,"result":{"removed":false,
    "replacementCheckoutAtPath":true,"warning":"A checkout is still at the path."}}"#;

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
fn probe_reads_whether_the_runtime_is_reachable() {
    let fake = FakeCmd::new();
    fake.once(
        &format!("{BIN} status"),
        CmdOutput::ok(sample("status-down.json")),
    );
    fake.once(
        &format!("{BIN} status"),
        CmdOutput::ok(sample("status-up.json")),
    );
    let o = orca(&fake);
    let down = o.probe(Path::new("/srv/repo")).unwrap_err();
    assert_eq!(
        down,
        "orca status failed (0): [runtime_unavailable] Orca is not reachable (runtime not_running)"
    );
    assert!(se::is_unreachable(&down));
    assert_eq!(o.probe(Path::new("/srv/repo")), Ok(()));
    let line = format!("{BIN} status --json");
    assert_eq!(fake.calls(), [line.clone(), line]);
    let spec = &fake.specs()[0];
    assert!(spec.env.iter().any(|(k, v)| {
        k == "PATH"
            && v.to_string_lossy()
                .starts_with("/Applications/Orca.app/bin:")
    }));
}

#[test]
fn still_down_unless_the_runtime_answers() {
    let fake = FakeCmd::new();
    fake.once(
        &format!("{BIN} status"),
        CmdOutput::ok(sample("status-down.json")),
    );
    fake.once(
        &format!("{BIN} status"),
        CmdOutput::ok(sample("status-up.json")),
    );
    let o = orca(&fake);
    assert!(o.still_down(Path::new("/r")));
    assert!(!o.still_down(Path::new("/r")));
    // Not runnable at all: down.
    assert!(o.still_down(Path::new("/r")));
}

#[test]
fn failures_carry_the_code_and_message_of_the_answer() {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} worktree rm"),
        failed(1, sample("error-runtime-unavailable.json")),
    );
    let e = orca(&fake).worktree_delete("repo1::/wt/a").unwrap_err();
    assert!(
        e.starts_with("orca worktree rm failed (1): [runtime_unavailable] Could not read Orca"),
        "{e}"
    );
    assert!(se::is_unreachable(&e) && !se::is_refusal(&e));
}

#[test]
fn a_code_less_failure_keeps_stderr_and_a_kill_reads_timed_out() {
    let fake = FakeCmd::new();
    fake.once(
        &format!("{BIN} worktree rm"),
        CmdOutput::fail(2, "  boom\n"),
    );
    fake.once(
        &format!("{BIN} worktree rm"),
        CmdOutput {
            code: None,
            timed_out: true,
            ..CmdOutput::default()
        },
    );
    let o = orca(&fake);
    assert_eq!(
        o.worktree_delete("x").unwrap_err(),
        "orca worktree rm failed (2): boom"
    );
    let killed = o.worktree_delete("x").unwrap_err();
    assert_eq!(killed, "orca worktree rm failed (signal): timed out");
    assert!(se::is_timeout(&killed));
    let gone = o.worktree_delete("x").unwrap_err();
    assert!(gone.starts_with("orca not runnable ("), "{gone}");
    assert!(se::is_unreachable(&gone));
}

#[test]
fn worktree_removal_and_close_build_the_documented_lines() {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} worktree rm"),
        CmdOutput::ok(sample("worktree-rm.json")),
    );
    fake.on(
        &format!("{BIN} terminal close"),
        CmdOutput::ok(sample("terminal-close.json")),
    );
    let o = orca(&fake);
    let id = "repo1::/srv/wt/kb-t-1-x";
    assert_eq!(o.worktree_delete(id), Ok(()));
    assert_eq!(o.worktree_delete_force(id), Ok(()));
    assert_eq!(o.worktree_close(id), Ok(()));
    assert_eq!(o.worktree_open("/srv/wt/kb-t-1-x", Some("T-1 x")), Ok(()));
    assert_eq!(
        fake.calls(),
        [
            format!("{BIN} worktree rm --worktree id:{id} --json"),
            format!("{BIN} worktree rm --worktree id:{id} --force --json"),
            format!("{BIN} terminal close --worktree id:{id} --all --json"),
        ]
    );
    assert_eq!(o.name(), "Orca");
}

#[test]
fn the_inventory_reads_the_repo_and_worktree_lists() {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} repo list"),
        CmdOutput::ok(sample("repo-list.json")),
    );
    fake.on(
        &format!("{BIN} worktree list"),
        CmdOutput::ok(sample("worktree-list.json")),
    );
    let inv = orca(&fake).inventory(Duration::from_secs(5)).unwrap();
    assert_eq!(
        inv.primaries,
        vec![(
            "/srv/scratch-repo".into(),
            "940f4c17-4a1e-415c-b3f8-cdc2dcfe250e".into()
        )]
    );
    assert_eq!(inv.items.len(), 3);
    assert_eq!(
        fake.calls(),
        [
            format!("{BIN} repo list --json"),
            format!("{BIN} worktree list --json")
        ]
    );
    assert_eq!(fake.specs()[0].timeout, Some(Duration::from_secs(5)));
}

#[test]
fn agents_are_listed_by_worktree_path_and_an_unknown_worktree_is_none() {
    let fake = FakeCmd::new();
    fake.once(
        &format!("{BIN} agent list"),
        CmdOutput::ok(sample("agent-list.json")),
    );
    fake.once(
        &format!("{BIN} agent list"),
        failed(1, sample("error-selector-not-found.json")),
    );
    fake.once(
        &format!("{BIN} agent list"),
        failed(1, sample("error-runtime-unavailable.json")),
    );
    let o = orca(&fake);
    let a = o
        .agent(
            "/srv/wt/kb-t-1-x",
            None,
            Some("Reply with the single word pong, nothing else."),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        a.stable_target_id.as_deref(),
        Some("4cffa211-b410-4c90-ab8e-e61f3f96a453")
    );
    assert_eq!(a.state, "idle");
    assert_eq!(o.agents("/srv/wt/gone"), Ok(None));
    let down = o.agents("/srv/wt/kb-t-1-x").unwrap_err();
    assert!(se::is_unreachable(&down), "{down}");
    assert_eq!(
        fake.calls()[0],
        format!("{BIN} agent list --worktree path:/srv/wt/kb-t-1-x --json")
    );
}

#[test]
fn the_last_text_is_read_by_session_id() {
    let fake = FakeCmd::new();
    fake.once(
        &format!("{BIN} agent read"),
        CmdOutput::ok(sample("agent-read.json")),
    );
    fake.once(
        &format!("{BIN} agent read"),
        failed(1, sample("error-agent-unknown.json")),
    );
    let o = orca(&fake);
    let text = o
        .last_text("/wt", "4cffa211-b410-4c90-ab8e-e61f3f96a453")
        .unwrap();
    assert_eq!(text.as_deref(), Some("pong"));
    assert_eq!(
        o.last_text("/wt", "11111111-2222-4333-8444-555555555555"),
        Ok(None)
    );
    assert_eq!(
        fake.calls()[0],
        format!("{BIN} agent read --id 4cffa211-b410-4c90-ab8e-e61f3f96a453 --limit 5 --json")
    );
}

#[test]
fn send_reaches_chats_and_says_false_for_a_terminal_or_unknown_agent() {
    let fake = FakeCmd::new();
    fake.once(
        &format!("{BIN} agent send"),
        CmdOutput::ok(sample("agent-send.json")),
    );
    fake.once(
        &format!("{BIN} agent send"),
        failed(1, sample("error-agent-terminal-unsupported.json")),
    );
    fake.once(
        &format!("{BIN} agent send"),
        failed(1, sample("error-agent-unknown.json")),
    );
    fake.once(
        &format!("{BIN} agent send"),
        failed(1, sample("error-runtime-unavailable.json")),
    );
    let o = orca(&fake);
    assert_eq!(
        o.send("/wt", "4cffa211-b410-4c90-ab8e-e61f3f96a453", "--hello"),
        Ok(true)
    );
    assert_eq!(
        o.send("/wt", "b47f6063-a8f9-4db3-95de-68ea651b67c6", "hi"),
        Ok(false)
    );
    assert_eq!(
        o.send("/wt", "11111111-2222-4333-8444-555555555555", "hi"),
        Ok(false)
    );
    assert!(se::is_unreachable(
        &o.send("/wt", "4cffa211-b410-4c90-ab8e-e61f3f96a453", "hi")
            .unwrap_err()
    ));
    assert_eq!(
        fake.calls()[0],
        format!("{BIN} agent send --id 4cffa211-b410-4c90-ab8e-e61f3f96a453 --text --hello --json")
    );
    // Sending never closes anything: the relay tries again later.
    assert_eq!(fake.calls().len(), 4);
}

#[test]
fn a_blank_worktree_is_created_in_the_repo_with_its_exact_branch() {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} worktree create"),
        CmdOutput::ok(sample("worktree-create.json")),
    );
    let made = orca(&fake)
        .create_worktree(
            "940f4c17-4a1e-415c-b3f8-cdc2dcfe250e",
            "940f4c17-4a1e-415c-b3f8-cdc2dcfe250e",
            "T-1 cap",
            "kb-t-1-cap",
        )
        .unwrap();
    assert_eq!(
        made.path.as_deref(),
        Some("/srv/orca/workspaces/scratch-repo/kb-t-1-cap")
    );
    assert_eq!(
        fake.calls(),
        [format!(
            "{BIN} worktree create --repo id:940f4c17-4a1e-415c-b3f8-cdc2dcfe250e --name kb-t-1-cap --branch kb-t-1-cap \
             --comment T-1 cap --setup skip --no-parent --json"
        )]
    );
    assert_eq!(fake.specs()[0].timeout, Some(se::CREATE_TIMEOUT));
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
        .launch("/srv/wt/kb-t-1-x", None, "T-1 x", "the brief")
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
        .launch("/wt/a", Some("opus"), "T-1 x", "go")
        .unwrap();
    assert_eq!(run.target, None);
    // The live catalog lists the aliases (`opus`) beside the full ids: an alias is kept.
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
        .launch("/srv/wt/kb-t-1-x", None, "T-1 x", "again")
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
    let e = o.launch("/wt", None, "T-1 x", "go").unwrap_err();
    assert_eq!(
        e,
        "orca agent launch failed (1): [runtime_timeout] No reply in time. (sent)"
    );
    assert!(se::is_timeout(&e));
    let e = o.launch("/wt", None, "T-1 x", "go").unwrap_err();
    assert!(!se::is_timeout(&e) && se::is_transient(&e), "{e}");
}

#[test]
fn a_removal_that_did_not_finish_is_an_error() {
    let fake = FakeCmd::new();
    fake.once(&format!("{BIN} worktree rm"), CmdOutput::ok(RM_REMOVING));
    fake.once(&format!("{BIN} worktree rm"), failed(1, RM_KEPT.into()));
    let o = orca(&fake);
    let running = o.worktree_delete("repo-1::/wt/a").unwrap_err();
    assert!(
        running.starts_with("orca worktree rm failed (0): [worktree_removal_in_progress]"),
        "{running}"
    );
    assert!(se::is_transient(&running) && !se::is_unreachable(&running));
    let kept = o.worktree_delete("repo-1::/wt/a").unwrap_err();
    assert_eq!(
        kept,
        "orca worktree rm failed (1): [worktree_not_removed] A checkout is still at the path."
    );
    assert!(!se::is_transient(&kept) && !se::is_refusal(&kept));
}
