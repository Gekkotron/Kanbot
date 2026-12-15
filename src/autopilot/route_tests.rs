//! Per-project launchers (T-642): the sync probes only the launchers it needs and an outage
//! holds back only that launcher's cards; the cleanup and the resume go through the worker's
//! project's launcher; Orca's missing git counts come from git.

use serde_json::json;

use super::cleanup_run::cleanup_released;
use super::sync::run_sync;
use super::sync_fixture::{agent_rules, setup};
use super::testutil::Fixture;
use crate::domain::launcher::{ORCA as ORCA_KIND, SE as SE_KIND};
use crate::domain::worker::WorkerState;
use crate::ext::cmd::CmdOutput;

const ORCA: &str = "/fake/bin/orca";
const NOW: &str = "2026-12-08T10:00:00+00:00";

fn set_launcher(f: &Fixture, project: &str, launcher: &str) {
    f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE projects SET launcher=?1 WHERE id=?2",
                [launcher, project],
            )?;
            Ok(())
        })
        .unwrap();
}

fn orca_calls(f: &Fixture) -> Vec<String> {
    f.fake
        .calls()
        .into_iter()
        .filter(|c| c.starts_with(ORCA))
        .collect()
}

fn orca_ok(result: serde_json::Value) -> CmdOutput {
    CmdOutput::ok(json!({"ok": true, "result": result}).to_string())
}

fn orca_down(f: &Fixture) {
    f.fake.on(
        &format!("{ORCA} status"),
        orca_ok(json!({"runtime": {"state": "not_running", "reachable": false}})),
    );
}

const DOWN: &str = "orca status failed (0): [runtime_unavailable] Orca is not reachable \
                    (runtime not_running)";

#[test]
fn the_sync_asks_orca_nothing_while_no_orca_project_has_workers() {
    let s = setup();
    agent_rules(&s, "working", "");
    s.f.project("idle-orca", "normal");
    set_launcher(&s.f, "idle-orca", "orca");
    let msg = run_sync(&s.f.ctx);
    assert!(msg.starts_with("synced 1 card(s)"), "{msg}");
    assert!(orca_calls(&s.f).is_empty(), "{:?}", orca_calls(&s.f));
}

#[test]
fn a_closed_orca_holds_back_its_own_cards_only() {
    let s = setup();
    agent_rules(&s, "working", "");
    s.f.project("on-orca", "normal");
    set_launcher(&s.f, "on-orca", "orca");
    let card = s.f.card_in("on-orca", "b", "in_progress", "normal");
    s.f.worker(&card, "on-orca", WorkerState::Running, Some("/work/orca-1"));
    orca_down(&s.f);
    let msg = run_sync(&s.f.ctx);
    assert_eq!(
        msg,
        format!("skip: Orca not reachable ({DOWN}); skipped {card}; synced 1 card(s)")
    );
    assert_eq!(orca_calls(&s.f), [format!("{ORCA} status --json")]);
}

#[test]
fn a_board_whose_only_launcher_is_down_skips_the_pass_naming_it() {
    let s = setup();
    for p in ["default", "demo"] {
        set_launcher(&s.f, p, "orca");
    }
    orca_down(&s.f);
    let msg = run_sync(&s.f.ctx);
    assert_eq!(msg, format!("skip: board or Orca not reachable ({DOWN})"));
    assert!(
        !s.f.fake
            .calls()
            .iter()
            .any(|c| c.starts_with("/fake/bin/se")),
        "super.engineering is not asked"
    );
}

/// A released worker of a Done card on an Orca project, whose PR is merged, its worktree a
/// real directory that Orca lists without git counts.
fn orca_cleanup(status_porcelain: &str, head: &str) -> (Fixture, String, String) {
    let f = Fixture::new();
    let repo = f.project("demo", "normal");
    set_launcher(&f, "demo", "orca");
    let card = f.card_in("demo", "a card", "done", "normal");
    let wt = f.dir.path().join("wt-1");
    std::fs::create_dir_all(&wt).unwrap();
    let wt = wt.to_string_lossy().into_owned();
    let w = f.worker(&card, "demo", WorkerState::Done, Some(&wt));
    f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE workers SET pr='https://github.com/o/r/pull/7' WHERE id=?1",
                [w],
            )?;
            Ok(())
        })
        .unwrap();
    f.fake.on(
        &format!("{ORCA} repo list"),
        orca_ok(json!({"repos": [{"id": "r1", "path": repo, "kind": "git"}]})),
    );
    f.fake.on(
        &format!("{ORCA} worktree list"),
        orca_ok(json!({"worktrees": [
            {"id": "r1::/repo", "repoId": "r1", "path": repo, "isMainWorktree": true},
            {"id": format!("r1::{wt}"), "repoId": "r1", "path": wt, "displayName": "wt-1",
             "branch": "refs/heads/wt-1"},
        ]})),
    );
    f.fake.on(
        &format!("git -C {wt} status --porcelain"),
        CmdOutput::ok(status_porcelain),
    );
    f.fake.on(
        &format!("git -C {wt} rev-parse HEAD"),
        CmdOutput::ok(format!("{head}\n")),
    );
    f.fake.on("gh auth token", CmdOutput::ok("tok\n"));
    f.fake.on(
        "gh pr view https://github.com/o/r/pull/7 --json state",
        CmdOutput::ok(r#"{"state":"MERGED"}"#),
    );
    f.fake.on(
        "gh pr view https://github.com/o/r/pull/7 --json headRefOid",
        CmdOutput::ok(r#"{"headRefOid":"abc123"}"#),
    );
    f.fake.on(
        &format!("{ORCA} worktree rm"),
        orca_ok(json!({"removed": true})),
    );
    f.fake.on(
        &format!("{ORCA} terminal close"),
        orca_ok(json!({"closed": 1})),
    );
    (f, card, wt)
}

#[test]
fn a_clean_merged_orca_worktree_at_the_pr_head_is_removed_through_orca() {
    let (f, card, wt) = orca_cleanup("", "abc123");
    let out = cleanup_released(&f.ctx, &f.ctx.gh(), NOW, &[]).unwrap();
    assert_eq!(out, [(card, "wt-1".into(), "deleted".into())]);
    assert!(
        orca_calls(&f).contains(&format!("{ORCA} worktree rm --worktree id:r1::{wt} --json")),
        "{:?}",
        orca_calls(&f)
    );
    assert!(!f.fake.calls().iter().any(|c| c.starts_with("/fake/bin/se")));
}

#[test]
fn the_extra_calls_for_an_orca_delete_are_pinned() {
    let (f, _card, wt) = orca_cleanup("", "abc123");
    cleanup_released(&f.ctx, &f.ctx.gh(), NOW, &[]).unwrap();
    let calls = f.fake.calls();
    let has = |needle: &str| calls.iter().filter(|c| c.contains(needle)).count();
    assert_eq!(
        has(&format!("git -C {wt} status --porcelain")),
        1,
        "{calls:?}"
    );
    assert_eq!(has(&format!("git -C {wt} rev-parse HEAD")), 1, "{calls:?}");
    assert_eq!(has("--json state"), 1, "{calls:?}");
    assert_eq!(has("--json headRefOid"), 1, "{calls:?}");
    assert_eq!(has("worktree rm"), 1, "{calls:?}");
    assert_eq!(has("terminal close"), 0, "{calls:?}");
    assert_eq!(has(" push"), 0, "{calls:?}");
}

#[test]
fn an_orca_worktree_with_changes_or_unpushed_commits_is_only_closed() {
    for (status, head, why) in [
        (" M src/a.rs\n", "abc123", "uncommitted"),
        ("", "def456", "HEAD is not the PR head"),
    ] {
        let (f, card, wt) = orca_cleanup(status, head);
        let out = cleanup_released(&f.ctx, &f.ctx.gh(), NOW, &[]).unwrap();
        assert_eq!(
            out,
            [(card.clone(), "wt-1".into(), "closed".into())],
            "{why}"
        );
        assert_eq!(
            f.comments(&card).last().unwrap().1,
            "worktree wt-1 closed, files kept on disk: uncommitted or unpushed work",
            "{why}"
        );
        assert!(
            orca_calls(&f).contains(&format!(
                "{ORCA} terminal close --worktree id:r1::{wt} --all --json"
            )),
            "{why}"
        );
        assert!(
            !orca_calls(&f).iter().any(|c| c.contains("worktree rm")),
            "{why}"
        );
    }
}

#[test]
fn the_cleanup_leaves_the_worktrees_of_a_launcher_that_is_down() {
    let (f, _card, _wt) = orca_cleanup("", "abc123");
    let out = cleanup_released(&f.ctx, &f.ctx.gh(), NOW, &["orca"]).unwrap();
    assert!(out.is_empty());
    assert!(orca_calls(&f).is_empty());
}

#[test]
fn a_gone_orca_worker_is_resumed_through_orca() {
    let f = Fixture::new();
    f.project("demo", "normal");
    set_launcher(&f, "demo", "orca");
    let wt = f.dir.path().join("wt-1");
    std::fs::create_dir_all(&wt).unwrap();
    let wt = wt.to_string_lossy().into_owned();
    let card = f.card_in("demo", "x", "in_progress", "normal");
    let row = f.worker(&card, "demo", WorkerState::Running, Some(&wt));
    f.ctx
        .store
        .write(|tx| {
            crate::store::worker_ops::set_gone_since(tx, row, Some("2026-01-01T00:00:00+00:00"))
        })
        .unwrap();
    f.fake.on(
        &format!("{ORCA} agent list"),
        orca_ok(json!({"agents": []})),
    );
    f.fake.on(
        &format!("{ORCA} agent launch"),
        orca_ok(json!({"outcome": {"kind": "structured", "sessionId": "chat-9"}})),
    );
    assert_eq!(super::resume::resume_gone(&f.ctx, &[ORCA_KIND]), [card]);
    let launch = orca_calls(&f)
        .into_iter()
        .find(|c| c.contains("agent launch"))
        .expect("an Orca launch");
    assert!(
        launch.starts_with(&format!(
            "{ORCA} agent launch --agent claude --worktree path:{wt} --prompt You are resuming"
        )),
        "{launch}"
    );
    assert_eq!(f.worker_row(row).target.as_deref(), Some("chat-9"));
    assert!(!f.fake.calls().iter().any(|c| c.starts_with("/fake/bin/se")));
}

/// A running worker of an `in_progress` card of `project`, gone since long ago, whose
/// worktree `name` exists.
fn gone_worker(f: &Fixture, project: &str, name: &str) -> (String, i64) {
    let wt = f.dir.path().join(name);
    std::fs::create_dir_all(&wt).unwrap();
    let card = f.card_in(project, name, "in_progress", "normal");
    let row = f.worker(&card, project, WorkerState::Running, wt.to_str());
    f.ctx
        .store
        .write(|tx| {
            crate::store::worker_ops::set_gone_since(tx, row, Some("2026-01-01T00:00:00+00:00"))
        })
        .unwrap();
    (card, row)
}

#[test]
fn a_gone_worker_of_a_launcher_that_is_down_waits_instead_of_being_blocked() {
    let f = Fixture::new();
    f.project("demo", "normal");
    set_launcher(&f, "demo", "orca");
    let (orca_card, orca_row) = gone_worker(&f, "demo", "wt-orca");
    let (se_card, _) = gone_worker(&f, "default", "wt-se");
    f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"terminal:new"}}"#),
    );
    assert_eq!(super::resume::resume_gone(&f.ctx, &[SE_KIND]), [se_card]);
    assert!(orca_calls(&f).is_empty(), "{:?}", orca_calls(&f));
    assert_eq!(f.status(&orca_card), "in_progress");
    assert_eq!(f.worker_row(orca_row).state, WorkerState::Running);
}

#[test]
fn a_gone_worker_of_a_launcher_not_read_this_run_waits_instead_of_being_blocked() {
    // Every open project uses Orca, so super.engineering is not read this run; an archived
    // project on super.engineering still has a gone running worker.
    let f = Fixture::new();
    f.project("old", "normal");
    let (se_card, se_row) = gone_worker(&f, "old", "wt-se");
    f.ctx
        .store
        .write(|tx| {
            tx.execute("UPDATE projects SET archived=1 WHERE id='old'", [])?;
            Ok(())
        })
        .unwrap();
    set_launcher(&f, "default", "orca");
    let kinds = super::launchers::in_use(&f.ctx).unwrap();
    assert_eq!(kinds, [ORCA_KIND]);
    f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::fail(1, "super.engineering is down"),
    );
    assert!(super::resume::resume_gone(&f.ctx, &kinds).is_empty());
    assert!(
        !f.fake.calls().iter().any(|c| c.starts_with("/fake/bin/se")),
        "{:?}",
        f.fake.calls()
    );
    assert_eq!(f.status(&se_card), "in_progress");
    assert_eq!(f.worker_row(se_row).state, WorkerState::Running);
}

#[test]
fn a_clean_orca_worktree_of_a_card_without_a_pr_on_the_target_is_removed() {
    let (f, card, wt) = orca_cleanup("", "abc123");
    // the card has no PR: the worker row's PR goes
    f.ctx
        .store
        .write(|tx| {
            tx.execute("UPDATE workers SET pr=NULL", [])?;
            Ok(())
        })
        .unwrap();
    f.fake.on(
        &format!("git -C {wt} rev-list --count origin/main..HEAD"),
        CmdOutput::ok("0\n"),
    );
    let out = cleanup_released(&f.ctx, &f.ctx.gh(), NOW, &[]).unwrap();
    assert_eq!(out, [(card, "wt-1".into(), "deleted".into())]);
    assert!(
        orca_calls(&f).contains(&format!("{ORCA} worktree rm --worktree id:r1::{wt} --json")),
        "{:?}",
        orca_calls(&f)
    );
}
