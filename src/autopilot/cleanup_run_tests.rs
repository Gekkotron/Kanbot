use super::*;
use crate::autopilot::start_end::HALF_STARTED;
use crate::autopilot::testutil::Fixture;
use crate::domain::worker::WorkerState;
use crate::ext::cmd::CmdOutput;
use crate::store::worker_ops;

pub(super) const NOW: &str = "2026-12-08T10:00:00+00:00";
pub(super) const LATER: &str = "2026-12-08T12:00:00+00:00";

pub(super) struct Case {
    pub(super) f: Fixture,
    pub(super) card: String,
    pub(super) worker: i64,
    pub(super) wt: String,
}

/// A released worker on a card in `status`, its worktree a real directory, and a fake
/// `se workspace list` with the primary checkout and that worktree.
pub(super) fn case(status: &str, pr: &str, local: (i64, i64)) -> Case {
    let f = Fixture::new();
    let repo = f.project("demo", "normal");
    let card = f.card_in("demo", "a card", status, "normal");
    let wt = f.dir.path().join("wt-1");
    std::fs::create_dir_all(&wt).unwrap();
    let wt = wt.to_string_lossy().into_owned();
    let worker = f.worker(&card, "demo", WorkerState::Done, Some(&wt));
    let list = serde_json::json!({"workspaces": [
        {"id": "w0", "project_id": "p1", "path": repo, "is_primary": true},
        {"id": "w1", "project_id": "p1", "path": wt, "worktree": "wt-1",
         "pr": {"state": pr}, "local": {"uncommitted": local.0, "unpushed": local.1}},
    ]});
    f.fake.on(
        "/fake/bin/se workspace list",
        CmdOutput::ok(list.to_string()),
    );
    Case {
        f,
        card,
        worker,
        wt,
    }
}

pub(super) fn run(c: &Case, now: &str) -> Vec<(String, String, String)> {
    cleanup_released(&c.f.ctx, &c.f.ctx.gh(), now, &[]).unwrap()
}

#[test]
fn a_done_merged_clean_worktree_is_deleted_and_commented() {
    let c = case("done", "MERGED", (0, 0));
    c.f.fake
        .on("/fake/bin/se worktree delete w1", CmdOutput::ok("{}"));
    let out = run(&c, NOW);
    assert_eq!(out, [(c.card.clone(), "wt-1".into(), "deleted".into())]);
    let row = c.f.worker_row(c.worker);
    assert_eq!(row.worktree_cleanup.as_deref(), Some("deleted"));
    assert_eq!(row.cleanup_checked.as_deref(), Some(NOW));
    let comments = c.f.comments(&c.card);
    assert_eq!(
        comments.last().unwrap(),
        &(
            "agent:kanban-sync".to_string(),
            "worktree wt-1 deleted".to_string()
        )
    );
    assert!(run(&c, LATER).is_empty(), "deleted is final");
}

#[test]
fn a_blocked_card_is_closed_not_deleted_and_rechecked_quietly() {
    let c = case("blocked", "OPEN", (0, 0));
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    let out = run(&c, NOW);
    assert_eq!(out[0].2, "closed");
    assert_eq!(
        c.f.comments(&c.card).last().unwrap().1,
        "worktree wt-1 closed, files kept on disk: card blocked"
    );
    let calls = c.f.fake.calls().len();
    // within the hour: not pending
    assert!(run(&c, "2026-12-08T10:30:00+00:00").is_empty());
    assert_eq!(c.f.fake.calls().len(), calls);
    // an hour later: checked again, same result, no se close and no new comment
    assert!(run(&c, LATER).is_empty());
    assert_eq!(
        c.f.fake
            .calls()
            .iter()
            .filter(|l| l.contains("worktree close"))
            .count(),
        1
    );
    assert_eq!(
        c.f.comments(&c.card)
            .iter()
            .filter(|(_, t)| t.contains("closed"))
            .count(),
        1
    );
    assert_eq!(
        c.f.worker_row(c.worker).cleanup_checked.as_deref(),
        Some(LATER)
    );
}

#[test]
fn a_closed_worktree_is_deleted_once_the_card_is_done_and_merged() {
    let c = case("blocked", "MERGED", (0, 0));
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    c.f.fake
        .on("/fake/bin/se worktree delete w1", CmdOutput::ok("{}"));
    run(&c, NOW);
    c.f.ctx
        .store
        .write(|tx| crate::store::task_ops::move_to(tx, &c.card, "done", "user", None, None, None))
        .unwrap();
    let out = run(&c, LATER);
    assert_eq!(out[0].2, "deleted");
}

#[test]
fn unmerged_or_dirty_done_cards_are_closed_with_the_reason() {
    let c = case("done", "OPEN", (0, 0));
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    c.f.fake
        .on("gh pr view", CmdOutput::ok(r#"{"state":"OPEN"}"#));
    run(&c, NOW);
    assert!(
        c.f.comments(&c.card)
            .last()
            .unwrap()
            .1
            .ends_with("PR not merged")
    );

    let d = case("done", "MERGED", (2, 0));
    d.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    run(&d, NOW);
    assert!(
        d.f.comments(&d.card)
            .last()
            .unwrap()
            .1
            .ends_with("uncommitted or unpushed work")
    );
}

#[test]
fn github_decides_when_the_item_does_not_know_the_pr() {
    let c = case("done", "", (0, 0));
    c.f.ctx
        .store
        .write(|tx| {
            crate::store::task_ops::add_link(tx, &c.card, "pr", "https://github.com/o/r/pull/4")
        })
        .unwrap();
    c.f.fake.on(
        "gh pr view https://github.com/o/r/pull/4 --json state",
        CmdOutput::ok(r#"{"state":"MERGED"}"#),
    );
    c.f.fake
        .on("/fake/bin/se worktree delete w1", CmdOutput::ok("{}"));
    assert_eq!(run(&c, NOW)[0].2, "deleted");
}

#[test]
fn a_refused_delete_closes_instead() {
    let c = case("done", "MERGED", (0, 0));
    c.f.fake.on(
        "/fake/bin/se worktree delete w1",
        CmdOutput::fail(2, "locked"),
    );
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    assert_eq!(run(&c, NOW)[0].2, "closed");
    assert!(
        c.f.comments(&c.card)
            .last()
            .unwrap()
            .1
            .contains("delete refused")
    );
}

#[test]
fn failures_are_commented_and_retried_after_an_hour() {
    let c = case("blocked", "OPEN", (0, 0));
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::fail(1, "boom"));
    assert_eq!(run(&c, NOW)[0].2, "failed");
    assert!(
        c.f.comments(&c.card)
            .last()
            .unwrap()
            .1
            .ends_with(". Clean it up by hand.")
    );
    assert_eq!(
        c.f.worker_row(c.worker).worktree_cleanup.as_deref(),
        Some("failed")
    );
    assert!(run(&c, "2026-12-08T10:10:00+00:00").is_empty());
    assert!(
        run(&c, LATER).is_empty(),
        "same failure again: no new report"
    );
}

#[test]
fn a_worktree_gone_from_disk_is_final_and_silent() {
    let c = case("done", "MERGED", (0, 0));
    std::fs::remove_dir_all(&c.wt).unwrap();
    // se no longer lists it either
    let f = Fixture::new();
    let repo = f.project("demo", "normal");
    let card = f.card_in("demo", "gone", "done", "normal");
    let id = f.worker(&card, "demo", WorkerState::Done, Some("/nonexistent/wt-x"));
    f.fake.on(
        "/fake/bin/se workspace list",
        CmdOutput::ok(
            serde_json::json!({"w": [{"id":"w0","project_id":"p1","path":repo,"is_primary":true}]})
                .to_string(),
        ),
    );
    let out = cleanup_released(&f.ctx, &f.ctx.gh(), NOW, &[]).unwrap();
    assert_eq!(out[0].2, "gone");
    assert_eq!(f.worker_row(id).worktree_cleanup.as_deref(), Some("gone"));
    assert!(f.comments(&card).is_empty(), "no comment for gone");
}

#[test]
fn not_final_cards_wait_and_make_no_se_call() {
    let c = case("in_progress", "OPEN", (0, 0));
    assert!(run(&c, NOW).is_empty());
    assert!(c.f.fake.calls().is_empty());
    assert_eq!(c.f.worker_row(c.worker).worktree_cleanup, None);
    // a recorded closed result is re-stamped instead
    c.f.ctx
        .store
        .write(|tx| worker_ops::record_cleanup(tx, c.worker, &c.wt, None, "failed", NOW))
        .unwrap();
    assert!(run(&c, LATER).is_empty());
    assert_eq!(
        c.f.worker_row(c.worker).cleanup_checked.as_deref(),
        Some(LATER)
    );
    assert!(c.f.fake.calls().is_empty());
}

#[test]
fn se_unreachable_is_a_failed_result_with_its_message() {
    let f = Fixture::new();
    f.project("demo", "normal");
    let card = f.card_in("demo", "x", "blocked", "normal");
    f.worker(
        &card,
        "demo",
        WorkerState::Blocked,
        Some("/nonexistent/wt-y"),
    );
    f.fake.missing("/fake/bin/se");
    let out = cleanup_released(&f.ctx, &f.ctx.gh(), NOW, &[]).unwrap();
    assert_eq!(out[0].2, "failed");
    assert!(
        f.comments(&card)
            .last()
            .unwrap()
            .1
            .contains("se not runnable")
    );
}

/// A card its own worker blocked on a transient error, with a released worker that can be
/// re-opened.
fn worker_blocked(archived: bool) -> Case {
    let c = case("in_progress", "OPEN", (0, 0));
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    let (card, worker) = (c.card.clone(), c.worker);
    c.f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE workers SET released_by=?2 WHERE id=?1",
                rusqlite::params![worker, crate::domain::actor::SYNC_RELEASER],
            )?;
            crate::store::task_ops::move_to(
                tx,
                &card,
                "blocked",
                &format!("claude:{card}"),
                Some("Blocked: API Error: Connection error."),
                None,
                None,
            )?;
            if archived {
                crate::store::task_ops::archive(tx, &card, true, "user", None)?;
            }
            Ok(())
        })
        .unwrap();
    c
}

#[test]
fn a_worker_blocked_card_that_comes_back_keeps_its_worktree() {
    let c = worker_blocked(false);
    assert!(run(&c, NOW).is_empty());
    assert!(c.f.worker_row(c.worker).worktree_cleanup.is_none());
    assert!(
        !c.f.fake
            .calls()
            .iter()
            .any(|l| l.contains("worktree close"))
    );
}

#[test]
fn a_read_error_on_a_worker_block_keeps_its_worktree() {
    let c = worker_blocked(false);
    // The block's history row cannot be read (a blob where text belongs). The cleanup's own
    // card read keeps no history rows, so only the check whether the card comes back fails.
    c.f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE task_history SET actor = x'00' WHERE to_status = 'blocked'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(run(&c, NOW).is_empty());
    assert!(c.f.worker_row(c.worker).worktree_cleanup.is_none());
    assert!(
        !c.f.fake
            .calls()
            .iter()
            .any(|l| l.contains("worktree close")),
        "a read error must not close the worktree"
    );
}

#[test]
fn an_archived_worker_blocked_card_gets_its_worktree_closed() {
    let c = worker_blocked(true);
    let out = run(&c, NOW);
    assert_eq!(out.first().map(|o| o.2.as_str()), Some("closed"), "{out:?}");
}

/// A card the autopilot blocked because its worker did not start in the worktree it made
/// (`error` is why), with the worker row released as blocked.
fn half_started(error: &str, archived: bool) -> Case {
    let c = case("in_progress", "OPEN", (0, 0));
    c.f.fake
        .on("/fake/bin/se worktree close w1", CmdOutput::ok("{}"));
    let (card, worker) = (c.card.clone(), c.worker);
    let comment = format!("autopilot: worktree {}{HALF_STARTED}{error}", c.wt);
    c.f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE workers SET state='blocked', released_by=?2 WHERE id=?1",
                rusqlite::params![worker, crate::domain::actor::AUTOPILOT_ACTOR],
            )?;
            crate::store::task_ops::move_to(
                tx,
                &card,
                "blocked",
                crate::domain::actor::AUTOPILOT_ACTOR,
                Some(&comment),
                None,
                None,
            )?;
            if archived {
                crate::store::task_ops::archive(tx, &card, true, "user", None)?;
            }
            Ok(())
        })
        .unwrap();
    c
}

#[test]
fn a_half_started_card_that_will_be_retried_keeps_its_worktree() {
    let c = half_started("could not configure socket: Invalid argument", false);
    assert!(run(&c, NOW).is_empty());
    assert!(c.f.worker_row(c.worker).worktree_cleanup.is_none());
    assert!(
        !c.f.fake
            .calls()
            .iter()
            .any(|l| l.contains("worktree close"))
    );
}

#[test]
fn a_permanent_or_archived_half_started_card_gets_its_worktree_closed() {
    for c in [
        half_started("permission denied", false),
        half_started("could not configure socket: Invalid argument", true),
    ] {
        let out = run(&c, NOW);
        assert_eq!(out.first().map(|o| o.2.as_str()), Some("closed"), "{out:?}");
    }
}
