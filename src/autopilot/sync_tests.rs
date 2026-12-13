use std::path::Path;

use super::*;
use crate::autopilot::sync_fixture::*;
use crate::domain::worker::WorkerState;
use crate::ext::cmd::CmdOutput;
use crate::store::workers;

#[test]
fn without_se_the_pass_is_skipped_as_unreachable() {
    let s = setup();
    s.f.fake.missing("/fake/bin/se");
    let msg = run_sync(&s.f.ctx);
    assert!(
        msg.starts_with("skip: board or super.engineering not reachable (se not runnable"),
        "{msg}"
    );
}

#[test]
fn a_working_card_gets_its_status_pr_and_ci() {
    let s = setup();
    agent_rules(&s, "working", "implementing");
    s.f.fake.on(
        "gh pr list --head feat/x",
        CmdOutput::ok(format!(r#"[{{"url":"{PR}"}}]"#)),
    );
    s.f.fake.on(
        &format!("gh pr view {PR}"),
        CmdOutput::ok(
            r#"{"number":7,"state":"OPEN","statusCheckRollup":[{"conclusion":"SUCCESS"}]}"#,
        ),
    );
    s.f.fake.on("gh auth token", CmdOutput::ok("tok"));
    let mut rx = s.f.ctx.hub.subscribe();
    let msg = run_sync(&s.f.ctx);
    assert_eq!(msg, "synced 1 card(s)");
    let st = status(&s).unwrap();
    assert_eq!(
        (
            st.state.as_str(),
            st.worktree.as_deref(),
            st.pr_url.as_deref(),
            st.pr_number,
            st.ci.as_deref()
        ),
        ("working", Some("wt-1"), Some(PR), Some(7), Some("success"))
    );
    assert_eq!(st.source, "agent:kanban-sync");
    let m = memo(&s).unwrap();
    assert_eq!(
        (m.pr_url.as_deref(), m.pr_number, m.ci.as_deref()),
        (Some(PR), Some(7), Some("success"))
    );
    assert_eq!(m.last_state.as_deref(), Some("working"));
    assert_eq!(
        rx.try_recv().unwrap(),
        serde_json::json!({"type": "agent", "id": s.card})
    );
    assert_eq!(
        *s.f.hooks.reviews.lock().unwrap(),
        std::slice::from_ref(&s.card)
    );
    // the gh calls ran in the worktree with the account's token
    let list =
        s.f.fake
            .specs()
            .into_iter()
            .find(|c| c.line().starts_with("gh pr list"))
            .unwrap();
    assert_eq!(list.cwd.as_deref(), Some(Path::new(&s.wt)));
    assert!(list.env.iter().any(|(k, v)| k == "GH_TOKEN" && v == "tok"));
}

#[test]
fn an_unchanged_status_is_not_pushed_again_within_the_heartbeat() {
    let s = setup();
    agent_rules(&s, "working", "implementing");
    run_sync(&s.f.ctx);
    let first = status(&s).unwrap().updated_at;
    s.f.ctx.hub.publish(serde_json::json!(null));
    let mut rx = s.f.ctx.hub.subscribe();
    run_sync(&s.f.ctx);
    assert!(rx.try_recv().is_err(), "no second push");
    assert_eq!(status(&s).unwrap().updated_at, first);
    assert_eq!(s.f.hooks.reviews.lock().unwrap().len(), 1);
}

#[test]
fn a_gh_failure_keeps_the_last_known_pr() {
    let s = setup();
    agent_rules(&s, "working", "x");
    s.f.ctx
        .store
        .write(|tx| {
            worker_sync::put(
                tx,
                &SyncMemo {
                    task_id: s.card.clone(),
                    pr_url: Some(PR.into()),
                    pr_number: Some(7),
                    ci: Some("pending".into()),
                    ..Default::default()
                },
            )
        })
        .unwrap();
    s.f.fake.missing("gh");
    run_sync(&s.f.ctx);
    let st = status(&s).unwrap();
    assert_eq!(
        (st.pr_url.as_deref(), st.pr_number, st.ci.as_deref()),
        (Some(PR), Some(7), Some("pending"))
    );
}

#[test]
fn gone_since_is_set_on_the_first_miss_and_cleared_when_the_worker_returns() {
    let s = setup();
    let wt = s.wt.clone();
    s.f.fake.once(
        &format!("/fake/bin/se agents list --worktree {wt}"),
        CmdOutput {
            code: Some(1),
            stdout: r#"{"error":{"code":"not_found","message":"no workspace"}}"#.into(),
            ..Default::default()
        },
    );
    s.f.fake.once(
        &format!("/fake/bin/se agents list --worktree {wt}"),
        CmdOutput {
            code: Some(1),
            stdout: r#"{"error":{"code":"not_found","message":"no workspace"}}"#.into(),
            ..Default::default()
        },
    );
    s.f.fake.on(
        &format!("/fake/bin/se agents list --worktree {wt}"),
        agents("working", "t:1"),
    );
    s.f.fake.on(
        &format!("/fake/bin/se agent read --worktree {wt}"),
        read("back"),
    );
    s.f.fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    s.f.fake.missing("gh");
    run_sync(&s.f.ctx);
    assert_eq!(status(&s).unwrap().state, "gone");
    let first =
        s.f.worker_row(s.worker)
            .gone_since
            .expect("set on the first miss");
    run_sync(&s.f.ctx);
    assert_eq!(
        s.f.worker_row(s.worker).gone_since,
        Some(first),
        "the first time is kept"
    );
    run_sync(&s.f.ctx);
    assert_eq!(
        s.f.worker_row(s.worker).gone_since,
        None,
        "re-found: cleared"
    );
    assert_eq!(status(&s).unwrap().state, "working");
}

#[test]
fn a_restarted_app_gives_the_worker_a_new_target() {
    let s = setup();
    let wt = &s.wt;
    s.f.fake.on(
        &format!("/fake/bin/se agents list --worktree {wt}"),
        agents("working", "t:new"),
    );
    s.f.fake.on(
        &format!("/fake/bin/se agent read --worktree {wt} --to id:t:new"),
        read("hi"),
    );
    s.f.fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    s.f.fake.missing("gh");
    run_sync(&s.f.ctx);
    assert_eq!(s.f.worker_row(s.worker).target.as_deref(), Some("t:new"));
}

#[test]
fn a_se_failure_skips_the_card_for_this_pass() {
    let s = setup();
    let wt = &s.wt;
    s.f.fake.on(
        &format!("/fake/bin/se agents list --worktree {wt}"),
        CmdOutput::fail(2, "boom"),
    );
    s.f.fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    let msg = run_sync(&s.f.ctx);
    let head = format!("synced 0 card(s); 1 failed (first: {}: ", s.card);
    assert!(msg.starts_with(&head) && msg.contains("boom"), "{msg}");
    assert_eq!(
        crate::autopilot::PassResult::classify(msg.clone()).error,
        Some(msg),
        "the status line's last_error shows it"
    );
    assert!(status(&s).is_none());
}

#[test]
fn a_closed_card_loses_its_status_once_and_is_then_left_alone() {
    let s = setup();
    agent_rules(&s, "working", "x");
    s.f.fake.missing("gh");
    run_sync(&s.f.ctx);
    assert!(status(&s).is_some());
    s.f.ctx
        .store
        .write(|tx| task_ops::move_to(tx, &s.card, "cancelled", "user", None, None, None))
        .unwrap();
    let msg = run_sync(&s.f.ctx);
    assert!(
        msg.starts_with(&format!("synced 1 card(s); released {} (done)", s.card)),
        "{msg}"
    );
    assert!(status(&s).is_none());
    assert_eq!(memo(&s).unwrap().pushed, None);
    assert!(run_sync(&s.f.ctx).starts_with("synced 0 card(s)"));
}

#[test]
fn finished_workers_are_released_and_reported() {
    let s = setup();
    agent_rules(&s, "idle", "all done");
    s.f.fake.missing("gh");
    s.f.ctx
        .store
        .write(|tx| task_ops::move_to(tx, &s.card, "blocked", "claude", Some("stuck"), None, None))
        .unwrap();
    let msg = run_sync(&s.f.ctx);
    assert!(
        msg.contains(&format!("released {} (blocked)", s.card)),
        "{msg}"
    );
    let row =
        s.f.ctx
            .store
            .read(|c| workers::current(c, &s.card))
            .unwrap()
            .unwrap();
    assert_eq!(row.state, WorkerState::Blocked);
}

#[test]
fn the_message_lists_cleanups() {
    let s = setup();
    s.f.fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    s.f.fake
        .on("/fake/bin/se workspace list", CmdOutput::fail(1, "down"));
    s.f.ctx
        .store
        .write(|tx| task_ops::move_to(tx, &s.card, "blocked", "claude", None, None, None))
        .unwrap();
    let msg = run_sync(&s.f.ctx);
    assert!(
        msg.contains("; worktrees ") && msg.contains("(failed)"),
        "{msg}"
    );
}

#[test]
fn clip_keeps_one_line_and_cuts_long_errors() {
    assert_eq!(clip("gh:\n  token expired", 200), "gh: token expired");
    assert_eq!(clip("éééé", 2), "éé…");
    assert_eq!(clip("abc", 3), "abc");
}

#[test]
fn a_comment_wake_during_the_pass_is_not_undone_by_its_save() {
    // T-612: the sync reads the memo of a released worker, then waits on gh; meanwhile a
    // comment wake hands comment 42 over and the intake queues 43. The sync's save keeps both.
    let s = setup();
    s.f.ctx
        .store
        .write(|tx| {
            crate::store::worker_ops::release(tx, s.worker, WorkerState::Done, "kanban-sync", "t")
                .map(|_| ())
        })
        .unwrap();
    s.f.ctx
        .store
        .write(|tx| crate::store::worker_sync::update(tx, &s.card, |m| m.waiting = vec![42]))
        .unwrap();
    agent_rules(&s, "working", "implementing");
    s.f.fake.on("gh auth token", CmdOutput::ok("tok"));
    let (store, card) = (s.f.ctx.store.clone(), s.card.clone());
    s.f.fake.on_fn("gh pr list", move |_| {
        store
            .write(|tx| {
                crate::store::worker_sync::update(tx, &card, |m| {
                    m.waiting = vec![43];
                    m.relayed.push(42);
                })
            })
            .unwrap();
        CmdOutput::ok("[]")
    });

    run_sync(&s.f.ctx);

    assert!(s.f.fake.calls().iter().any(|c| c.starts_with("gh pr list")));
    let m = memo(&s).unwrap();
    assert_eq!(m.waiting, [43], "42 is not woken a second time");
    assert_eq!(m.relayed, [42]);
}

/// The worktree's checked-out branch for the PR lookup, then `gh pr view` of [`PR`].
fn pr_on_branch(s: &Setup, checked_out: &str, pr_branch: &str) {
    s.f.fake.on(
        &format!("git -C {} rev-parse --abbrev-ref HEAD", s.wt),
        CmdOutput::ok(format!("{checked_out}\n")),
    );
    s.f.fake.on(
        &format!("gh pr list --head {pr_branch}"),
        CmdOutput::ok(format!(r#"[{{"url":"{PR}"}}]"#)),
    );
    s.f.fake.on(
        &format!("gh pr view {PR}"),
        CmdOutput::ok(r#"{"number":7,"state":"OPEN","statusCheckRollup":[]}"#),
    );
    s.f.fake.on("gh auth token", CmdOutput::ok("tok"));
}

#[test]
fn the_pr_is_found_on_the_branch_the_worker_switched_to() {
    let s = setup();
    agent_rules(&s, "idle", "done");
    pr_on_branch(&s, "fix/renamed", "fix/renamed");
    run_sync(&s.f.ctx);
    let st = status(&s).unwrap();
    assert_eq!((st.pr_url.as_deref(), st.pr_number), (Some(PR), Some(7)));
    assert!(
        !s.f.fake
            .calls()
            .iter()
            .any(|c| c.starts_with("gh pr list --head feat/x")),
        "the recorded branch is not asked once the checked-out one is known"
    );
}

#[test]
fn a_pr_left_on_the_recorded_branch_is_still_found_after_a_switch() {
    let s = setup();
    agent_rules(&s, "idle", "done");
    s.f.fake
        .on("gh pr list --head fix/renamed", CmdOutput::ok("[]"));
    pr_on_branch(&s, "fix/renamed", "feat/x");
    run_sync(&s.f.ctx);
    assert_eq!(status(&s).unwrap().pr_url.as_deref(), Some(PR));
}

#[test]
fn a_detached_head_falls_back_to_the_recorded_branch() {
    let s = setup();
    agent_rules(&s, "idle", "done");
    pr_on_branch(&s, "HEAD", "feat/x");
    run_sync(&s.f.ctx);
    assert_eq!(status(&s).unwrap().pr_url.as_deref(), Some(PR));
}

#[test]
fn a_worktree_gone_from_disk_gets_no_branch_lookup() {
    let s = setup();
    agent_rules(&s, "idle", "done");
    pr_on_branch(&s, "fix/renamed", "fix/renamed");
    std::fs::remove_dir(&s.wt).unwrap();
    let msg = run_sync(&s.f.ctx);
    assert_eq!(msg, "synced 1 card(s)");
    let calls = s.f.fake.calls();
    assert!(
        !calls
            .iter()
            .any(|c| c.starts_with("gh pr list") || c.starts_with("git ")),
        "{calls:?}"
    );
    assert_eq!(status(&s).unwrap().pr_url, None);
}

#[test]
fn a_worktree_gone_from_disk_still_follows_a_known_pr() {
    let s = setup();
    agent_rules(&s, "idle", "done");
    pr_on_branch(&s, "fix/renamed", "fix/renamed");
    s.f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE workers SET pr=?1 WHERE id=?2",
                rusqlite::params![PR, s.worker],
            )?;
            Ok(())
        })
        .unwrap();
    std::fs::remove_dir(&s.wt).unwrap();
    run_sync(&s.f.ctx);
    let st = status(&s).unwrap();
    assert_eq!((st.pr_url.as_deref(), st.pr_number), (Some(PR), Some(7)));
}
