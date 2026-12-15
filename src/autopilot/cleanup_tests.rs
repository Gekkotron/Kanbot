use super::*;
use crate::ext::FakeCmd;
use crate::ext::cmd::CmdOutput;
use crate::ext::se::Se;
use serde_json::{Value, json};

/// A cleanup item as `se workspace list` gives it.
fn it(v: &Value) -> WorktreeItem {
    WorktreeItem::from_se(v)
}

fn items() -> Vec<WorktreeItem> {
    [
        json!({"id": "w0", "project_id": "p1", "path": "/nonexistent/repo", "is_primary": true}),
        json!({"id": "w1", "project_id": "p1", "path": "/nonexistent/wt-a", "worktree": "wt-a",
            "pr": {"state": "MERGED"}, "local": {"uncommitted": 0, "unpushed": 0}}),
        json!({"id": "w2", "project_id": "p2", "path": "/nonexistent/other", "worktree": "wt-a"}),
    ]
    .iter()
    .map(it)
    .collect()
}

#[test]
fn find_item_stays_inside_the_projects_primary_checkout() {
    let items = items();
    let by_path = find_item(&items, "/nonexistent/repo", "/nonexistent/wt-a").unwrap();
    assert_eq!(by_path.id, "w1");
    let by_name = find_item(&items, "/nonexistent/repo", "wt-a").unwrap();
    assert_eq!(
        by_name.id, "w1",
        "a bare name matches the item's worktree field"
    );
    assert!(find_item(&items, "/nonexistent/unknown-repo", "wt-a").is_none());
    assert!(find_item(&items, "", "wt-a").is_none());
    assert!(find_item(&items, "/nonexistent/repo", "other").is_none());
}

#[test]
fn decide_checks_status_then_merge_then_cleanliness() {
    let clean = json!({"local": {"uncommitted": 0, "unpushed": 0}});
    let dirty = json!({"local": {"uncommitted": 1, "unpushed": 0}});
    let merged = |item: Value| {
        let mut v = item;
        v["pr"] = json!({"state": "merged"});
        v
    };
    assert_eq!(
        decide("blocked", &it(&clean), |_| panic!("gh is not asked")),
        (Action::Close, "card blocked".to_string())
    );
    assert_eq!(
        decide("done", &it(&clean), |_| CardPr::NotMerged),
        (Action::Close, "PR not merged".to_string())
    );
    assert_eq!(
        decide("done", &it(&merged(dirty.clone())), |_| CardPr::NotMerged),
        (Action::Close, "uncommitted or unpushed work".to_string())
    );
    assert_eq!(
        decide("done", &it(&clean), |_| CardPr::Merged),
        (Action::Delete, String::new())
    );
    assert_eq!(
        decide("done", &it(&merged(clean.clone())), |_| panic!(
            "item already says merged"
        )),
        (Action::Delete, String::new())
    );
    // counts that are missing are not zero
    assert_eq!(
        decide("done", &it(&merged(json!({}))), |_| CardPr::NotMerged).0,
        Action::Close
    );
}

fn ok_items() -> Result<Vec<WorktreeItem>, String> {
    Ok(items())
}

#[test]
fn evaluate_refuses_the_primary_and_unknown_worktrees() {
    let none = |_: &WorktreeItem| CardPr::NotMerged;
    assert_eq!(
        evaluate(
            "super.engineering",
            "/nonexistent/repo",
            "/nonexistent/repo",
            &ok_items(),
            "done",
            None,
            none
        ),
        Outcome::Result("failed", "primary worktree, left alone".into())
    );
    let primary_item = Ok([
        json!({"id": "w0", "project_id": "p1", "path": "/nonexistent/repo", "is_primary": true}),
        json!({"id": "w9", "project_id": "p1", "path": "/nonexistent/x", "worktree": "x", "is_primary": true}),
    ]
    .iter()
    .map(it)
    .collect());
    assert_eq!(
        evaluate(
            "super.engineering",
            "x",
            "/nonexistent/repo",
            &primary_item,
            "done",
            None,
            none
        ),
        Outcome::Result("failed", "primary worktree, left alone".into())
    );
    assert_eq!(
        evaluate(
            "super.engineering",
            "/nonexistent/missing",
            "/nonexistent/repo",
            &ok_items(),
            "done",
            None,
            none
        ),
        Outcome::Result("gone", String::new()),
        "not in se and not on disk"
    );
    let dir = tempfile::tempdir().unwrap();
    let here = dir.path().to_string_lossy().into_owned();
    assert_eq!(
        evaluate(
            "super.engineering",
            &here,
            "/nonexistent/repo",
            &ok_items(),
            "done",
            None,
            none
        ),
        Outcome::Result(
            "failed",
            "worktree not found in super.engineering for this project".into()
        )
    );
    assert_eq!(
        evaluate(
            "super.engineering",
            "wt-zzz",
            "/nonexistent/repo",
            &ok_items(),
            "done",
            None,
            none
        ),
        Outcome::Result(
            "failed",
            "worktree not found in super.engineering for this project".into()
        ),
        "a bare name has no path to check on disk"
    );
    assert_eq!(
        evaluate(
            "super.engineering",
            "wt-a",
            "/nonexistent/repo",
            &Err("se broke".into()),
            "done",
            None,
            none
        ),
        Outcome::Result("failed", "se broke".into())
    );
}

#[test]
fn evaluate_asks_for_the_decided_action() {
    let out = evaluate(
        "super.engineering",
        "/nonexistent/wt-a",
        "/nonexistent/repo",
        &ok_items(),
        "done",
        None,
        |_| CardPr::NotMerged,
    );
    assert_eq!(
        out,
        Outcome::Act {
            action: Action::Delete,
            item_id: "w1".into(),
            reason: String::new()
        }
    );
    let out = evaluate(
        "super.engineering",
        "/nonexistent/wt-a",
        "/nonexistent/repo",
        &ok_items(),
        "blocked",
        None,
        |_| CardPr::NotMerged,
    );
    assert_eq!(
        out,
        Outcome::Act {
            action: Action::Close,
            item_id: "w1".into(),
            reason: "card blocked".into()
        }
    );
}

#[test]
fn a_closed_worktree_that_still_closes_makes_no_se_call() {
    let out = evaluate(
        "super.engineering",
        "/nonexistent/wt-a",
        "/nonexistent/repo",
        &ok_items(),
        "blocked",
        Some("closed"),
        |_| CardPr::NotMerged,
    );
    assert_eq!(out, Outcome::Result("closed", "card blocked".into()));
    // but once it can be deleted the re-check acts
    let out = evaluate(
        "super.engineering",
        "/nonexistent/wt-a",
        "/nonexistent/repo",
        &ok_items(),
        "done",
        Some("closed"),
        |_| CardPr::NotMerged,
    );
    assert!(matches!(
        out,
        Outcome::Act {
            action: Action::Delete,
            ..
        }
    ));
}

#[test]
fn act_delete_falls_through_to_close_then_to_failed() {
    let se_bin = Path::new("/bin/se");
    let fake = FakeCmd::new();
    fake.on("/bin/se worktree delete ok", CmdOutput::ok("{}"));
    fake.on(
        "/bin/se worktree delete refused",
        CmdOutput::fail(3, "dirty"),
    );
    fake.on("/bin/se worktree close", CmdOutput::ok("{}"));
    let se = Se::new(&fake, se_bin);
    assert_eq!(
        act(&se, Action::Delete, "ok", String::new(), || Ok(())),
        ("deleted", String::new())
    );
    let (res, why) = act(&se, Action::Delete, "refused", String::new(), || Ok(()));
    assert_eq!(res, "closed");
    assert_eq!(why, "delete refused (se worktree delete failed (3): dirty)");
    assert_eq!(
        act(&se, Action::Close, "x", "card blocked".into(), || Ok(())),
        ("closed", "card blocked".into())
    );

    let fake = FakeCmd::new();
    fake.on("/bin/se worktree close", CmdOutput::fail(1, "no"));
    let se = Se::new(&fake, se_bin);
    let (res, why) = act(&se, Action::Close, "x", "card blocked".into(), || Ok(()));
    assert_eq!(res, "failed");
    assert_eq!(
        why,
        "card blocked; close failed (se worktree close failed (1): no)"
    );
}

#[test]
fn act_forces_a_no_upstream_refusal_only_when_verified() {
    let fake = FakeCmd::new();
    fake.on("/bin/se worktree delete a --force", CmdOutput::ok("{}"));
    fake.on(
        "/bin/se worktree delete b --force",
        CmdOutput::fail(2, "still refused"),
    );
    fake.on(
        "/bin/se worktree delete",
        CmdOutput::fail(2, "branch x with No Upstream (push state unverifiable)"),
    );
    fake.on("/bin/se worktree close", CmdOutput::ok("{}"));
    let se = Se::new(&fake, Path::new("/bin/se"));
    assert_eq!(
        act(&se, Action::Delete, "a", String::new(), || Ok(())),
        ("deleted", String::new())
    );
    let (res, why) = act(&se, Action::Delete, "b", String::new(), || Ok(()));
    assert_eq!(res, "closed");
    assert!(why.contains("forced delete refused"), "{why}");
    let (res, why) = act(&se, Action::Delete, "c", String::new(), || {
        Err("HEAD 1 is not the PR head 2".into())
    });
    assert_eq!(res, "closed");
    assert!(
        why.ends_with("; not forced: HEAD 1 is not the PR head 2"),
        "{why}"
    );
    assert!(!fake.calls().iter().any(|l| l.contains("delete c --force")));
}

fn no_pr_item(local: Value) -> WorktreeItem {
    it(&json!({"local": local}))
}

#[test]
fn a_done_card_without_a_pr_is_deleted_when_clean_and_on_the_target() {
    // no PR: the unpushed count does not matter, the commits decide (`landed`)
    assert_eq!(
        decide("done", &no_pr_item(json!({"uncommitted": 0})), |_| {
            CardPr::NoPr(Ok(()))
        }),
        (Action::Delete, String::new())
    );
    assert_eq!(
        decide(
            "done",
            &no_pr_item(json!({"uncommitted": 0, "unpushed": null})),
            |_| CardPr::NoPr(Ok(()))
        ),
        (Action::Delete, String::new())
    );
}

#[test]
fn a_done_card_without_a_pr_is_closed_with_why_otherwise() {
    assert_eq!(
        decide("done", &no_pr_item(json!({"uncommitted": 0})), |_| {
            CardPr::NoPr(Err("no PR and unmerged commits".into()))
        }),
        (Action::Close, "no PR and unmerged commits".to_string())
    );
    assert_eq!(
        decide("done", &no_pr_item(json!({"uncommitted": 2})), |_| {
            CardPr::NoPr(Ok(()))
        }),
        (Action::Close, "no PR and uncommitted work".to_string())
    );
    assert_eq!(
        decide("done", &no_pr_item(json!({"uncommitted": null})), |_| {
            CardPr::NoPr(Ok(()))
        }),
        (
            Action::Close,
            "no PR and uncommitted count unknown".to_string()
        )
    );
}

#[test]
fn an_item_with_a_pr_state_is_not_a_card_without_a_pr() {
    let mut open = no_pr_item(json!({"uncommitted": 0, "unpushed": 0}));
    open.pr_state = Some("OPEN".into());
    assert!(has_pr_state(&open));
    assert_eq!(
        decide("done", &open, |_| CardPr::NotMerged),
        (Action::Close, "PR not merged".to_string())
    );
}
