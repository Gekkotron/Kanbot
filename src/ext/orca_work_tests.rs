//! Orca backend tests: creating, launching and removing worktrees.

use super::*;

/// `worktree rm` answers Orca gives when the removal runs on or leaves a checkout. Built from
/// Orca's runtime code: a live run only ever answered `removed: true`.
const RM_REMOVING: &str = r#"{"id":"x","ok":true,"result":{"removed":false,"removing":true}}"#;
const RM_KEPT: &str = r#"{"id":"x","ok":true,"result":{"removed":false,
    "replacementCheckoutAtPath":true,"warning":"A checkout is still at the path."}}"#;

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
fn a_model_alias_of_orcas_catalog_is_launched_as_is() {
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

/// The `--model` Orca launches with when `model` is not an id of its catalog.
fn launched_model(model: &str) -> Option<String> {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} agent models"),
        CmdOutput::ok(sample("agent-models.json")),
    );
    fake.on(
        &format!("{BIN} agent list"),
        CmdOutput::ok(r#"{"ok":true,"result":{"agents":[]}}"#),
    );
    fake.on(
        &format!("{BIN} agent launch"),
        CmdOutput::ok(sample("agent-launch-terminal.json")),
    );
    orca(&fake)
        .launch("/wt/a", Provider::Claude, Some(model), "T-1 x", "go")
        .unwrap();
    let launch = fake.calls().pop().unwrap();
    assert!(
        launch.starts_with(&format!("{BIN} agent launch ")),
        "{launch}"
    );
    let at = launch.find(" --model ")? + " --model ".len();
    Some(launch[at..].split(' ').next().unwrap().to_string())
}

#[test]
fn a_model_missing_from_orcas_catalog_is_launched_as_another_id_or_the_default() {
    // Not an id of the live catalog: mapped to its newest `claude-sonnet-<version>`.
    assert_eq!(
        launched_model("Sonnet").as_deref(),
        Some("claude-sonnet-5-5")
    );
    // An older full id the catalog no longer lists: the provider's default, no `--model`.
    assert_eq!(launched_model("claude-opus-4-5"), None);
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

#[test]
fn a_codex_worker_launches_the_codex_agent_on_its_catalog() {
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
    orca(&fake)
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
fn a_codex_relaunch_closes_only_the_old_codex_agents_terminal() {
    let fake = FakeCmd::new();
    fake.on(
        &format!("{BIN} agent list"),
        CmdOutput::ok(sample("agent-list-mixed.json")),
    );
    fake.on(
        &format!("{BIN} terminal list"),
        CmdOutput::ok(sample("terminal-list.json")),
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
        .launch("/srv/wt/kb-t-1-x", Provider::Codex, None, "T-1 x", "again")
        .unwrap();
    let calls = fake.calls();
    assert_eq!(
        calls[2],
        format!("{BIN} terminal close --terminal term_codex --json")
    );
    // The old Claude agent and the shell next to it keep running.
    assert!(
        !calls
            .iter()
            .any(|c| c.contains("term_claude") || c.contains("--all")),
        "{calls:?}"
    );
    assert!(calls[3].starts_with(&format!("{BIN} agent launch --agent codex")));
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
