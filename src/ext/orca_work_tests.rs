//! Orca backend tests: creating and removing worktrees.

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
