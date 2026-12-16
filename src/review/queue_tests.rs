use std::sync::Arc;

use super::*;
use crate::ext::FakeCmd;
use crate::ext::cmd::CmdOutput;
use crate::review::fixture::{Fx, STARTED};
use crate::store::tasks;

fn spawn_env(fx: &Fx, n: usize) -> Vec<(String, String)> {
    fx.fake
        .specs()
        .iter()
        .filter(|s| s.program == "/opt/kanbot")
        .nth(n)
        .unwrap()
        .env
        .iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect()
}

#[test]
fn a_project_with_its_own_account_runs_its_review_as_that_account() {
    let fx = Fx::new();
    fx.card("T-1");
    fx.store
        .write(|tx| {
            crate::store::projects::update(
                tx,
                "default",
                &crate::store::projects::ProjectPatch {
                    gh_user: Some("alt".into()),
                    ..Default::default()
                },
            )
        })
        .unwrap();
    fx.fake.on("ps -o lstart= -p 4000", CmdOutput::ok(STARTED));
    assert_eq!(fx.submit("T-1"), Submitted::Started);
    let env = spawn_env(&fx, 0);
    assert!(
        env.contains(&("KANBAN_GH_USER".into(), "alt".into())),
        "{env:?}"
    );
}

#[test]
fn a_free_slot_starts_the_job_in_its_own_process() {
    let mut fx = Fx::new();
    fx.card("T-1");
    fx.fake.on("ps -o lstart= -p 4000", CmdOutput::ok(STARTED));
    assert_eq!(fx.submit("T-1"), Submitted::Started);
    assert_eq!(fx.spawned(), ["/opt/kanbot review T-1 button"]);
    let env = spawn_env(&fx, 0);
    assert!(env.contains(&("KANBAN_URL".into(), "http://board.test".into())));
    assert!(env.contains(&("LANG".into(), "en_US.UTF-8".into())));
    assert!(
        env.iter().all(|(k, _)| k != "KANBAN_GH_USER"),
        "the run keeps the board's account"
    );
    let row = fx
        .store
        .read(|c| command_ops::get_job(c, REVIEW_KEY, "T-1"))
        .unwrap()
        .unwrap();
    assert!(row.running);
    assert_eq!(
        (row.pid, row.proc_start.as_deref()),
        (Some(4000), Some("Mon Dec  8 10:00:00 2026"))
    );
    assert_eq!(row.rule_name, "review");
    let ctx: Value = serde_json::from_str(&row.ctx).unwrap();
    assert_eq!(
        ctx,
        json!({"task_id": "T-1", "mode": "button", "project_id": "default", "title": "a card"})
    );
    assert_eq!(fx.runs("T-1"), 1);
    assert!(
        fx.drain_live()
            .contains(&json!({"type": "jobs", "id": "T-1"}))
    );
}

#[test]
fn there_is_one_job_per_card() {
    let fx = Fx::new();
    for id in ["T-1", "T-2"] {
        fx.card(id);
    }
    assert_eq!(fx.submit("T-1"), Submitted::Started);
    assert_eq!(fx.submit("T-1"), Submitted::AlreadyRunning);
    assert_eq!(fx.submit("T-2"), Submitted::Queued);
    assert_eq!(fx.submit("T-2"), Submitted::AlreadyQueued);
    assert_eq!(fx.spawned().len(), 1);
    assert_eq!(fx.runs("T-1"), 1);
    assert_eq!(fx.runs("T-2"), 0);
}

#[test]
fn the_queue_is_fifo_and_capped_by_max_reviewers() {
    let fx = Fx::new();
    for id in ["T-1", "T-2", "T-3", "T-4"] {
        fx.card(id);
    }
    fx.submit("T-1");
    fx.submit("T-3");
    fx.submit("T-2");
    fx.submit("T-4");
    assert_eq!(
        fx.jobs(),
        [
            ("T-1".into(), true, None),
            ("T-3".into(), false, Some(1)),
            ("T-2".into(), false, Some(2)),
            ("T-4".into(), false, Some(3)),
        ]
    );
    fx.fake.release(4000, Some(0));
    fx.svc.tick();
    assert_eq!(
        fx.spawned(),
        [
            "/opt/kanbot review T-1 button",
            "/opt/kanbot review T-3 button"
        ]
    );
    assert_eq!(fx.jobs()[0], ("T-3".into(), true, None));
    assert_eq!(fx.jobs()[1], ("T-2".into(), false, Some(1)));
    // Raising the limit starts what now fits, in order.
    fx.set(&[("max_reviewers", 3)]);
    fx.svc.apply_limit();
    assert_eq!(fx.spawned().len(), 4);
    assert_eq!(fx.jobs().iter().filter(|j| j.1).count(), 3);
    assert_eq!(fx.runs("T-2"), 1);
}

#[test]
fn lowering_the_limit_stops_nothing_but_starts_nothing_new() {
    let fx = Fx::new();
    for id in ["T-1", "T-2", "T-3"] {
        fx.card(id);
    }
    fx.set(&[("max_reviewers", 2)]);
    fx.submit("T-1");
    fx.submit("T-2");
    fx.submit("T-3");
    fx.set(&[("max_reviewers", 1)]);
    fx.fake.release(4000, Some(0));
    fx.svc.tick();
    // T-2 still runs, so the one slot is taken: T-3 waits.
    assert_eq!(
        fx.jobs(),
        [("T-2".into(), true, None), ("T-3".into(), false, Some(1))]
    );
}

#[test]
fn exit_75_is_not_counted_as_a_run_and_other_codes_are() {
    let fx = Fx::new();
    fx.card("T-1");
    fx.submit("T-1");
    fx.fake.release(4000, Some(75));
    fx.svc.tick();
    assert_eq!(fx.runs("T-1"), 0);
    assert!(fx.jobs().is_empty());
    let rc: Option<i64> = fx
        .store
        .read(|c| {
            Ok(c.query_row(
                "SELECT last_rc FROM command_runs WHERE task_id='T-1'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(rc, Some(75));
    fx.submit("T-1");
    fx.fake.release(4001, Some(1));
    fx.svc.tick();
    assert_eq!(fx.runs("T-1"), 1);
    assert_eq!(fx.svc.status()["finished"][0]["rc"], 1);
}

#[test]
fn a_card_blocks_instead_of_running_a_fourth_time() {
    let fx = Fx::new();
    fx.card("T-1");
    for n in 0..3u32 {
        assert_eq!(fx.submit("T-1"), Submitted::Started);
        fx.fake.release(4000 + n, Some(0));
        fx.svc.tick();
    }
    assert_eq!(fx.runs("T-1"), 3);
    assert_eq!(fx.submit("T-1"), Submitted::MaxRuns(3));
    assert_eq!(fx.spawned().len(), 3);
    assert!(fx.jobs().is_empty());
    let task = fx
        .store
        .read(|c| tasks::get_required(c, &fx.svc.att_dir, "T-1", None))
        .unwrap();
    assert_eq!(task.status, "blocked");
    let last = task.history.last().unwrap();
    assert_eq!(last.actor, "automation");
    assert_eq!(
        last.comment.as_deref(),
        Some(
            "'review' already ran 3 times for this task (max_runs=3); not launching again. To allow new runs, a person or an interactive session must move the card out of Blocked, or a person must click Review & merge."
        )
    );
}

#[test]
fn a_fresh_budget_starts_a_card_that_used_up_its_runs() {
    let fx = Fx::new();
    fx.card("T-1");
    fx.store
        .write(|tx| command_ops::bump_runs(tx, REVIEW_KEY, "T-1", 3))
        .unwrap();
    let fresh = fx
        .svc
        .submit_with("T-1", "default", "a card", Mode::Button, true)
        .unwrap();
    assert_eq!(fresh, Submitted::Started);
    assert_eq!(fx.runs("T-1"), 1);
    assert_eq!(fx.spawned().len(), 1);
    let task = fx
        .store
        .read(|c| tasks::get_required(c, &fx.svc.att_dir, "T-1", None))
        .unwrap();
    assert_ne!(task.status, "blocked");
    assert!(task.history.iter().all(|h| h.actor != "automation"));
}

#[test]
fn a_fresh_budget_leaves_a_running_job_alone() {
    let fx = Fx::new();
    fx.card("T-1");
    assert_eq!(fx.submit("T-1"), Submitted::Started);
    let again = fx
        .svc
        .submit_with("T-1", "default", "a card", Mode::Button, true)
        .unwrap();
    assert_eq!(again, Submitted::AlreadyRunning);
    assert_eq!(fx.runs("T-1"), 1);
    assert_eq!(fx.spawned().len(), 1);
}

#[test]
fn a_spawn_failure_finishes_the_job_without_counting() {
    let fx = Fx::new();
    fx.card("T-1");
    fx.fake.missing("/opt/kanbot");
    assert_eq!(fx.submit("T-1"), Submitted::SpawnFailed);
    assert!(fx.jobs().is_empty());
    assert_eq!(fx.runs("T-1"), 0);
    assert_eq!(fx.svc.status()["finished"][0]["task_id"], "T-1");
}

#[test]
fn a_paused_board_queues_and_starts_after_unpausing() {
    let fx = Fx::new();
    fx.card("T-1");
    fx.set(&[("automation_paused", 1)]);
    assert_eq!(fx.submit("T-1"), Submitted::Queued);
    fx.svc.tick();
    assert!(fx.spawned().is_empty());
    fx.set(&[("automation_paused", 0)]);
    fx.svc.tick();
    assert_eq!(fx.spawned(), ["/opt/kanbot review T-1 button"]);
}

#[test]
fn history_keeps_the_last_twenty() {
    let fx = Fx::new();
    fx.card("T-1");
    for n in 0..22u32 {
        fx.set(&[("max_reviewers", 1)]);
        fx.store
            .write(|tx| command_ops::bump_runs(tx, REVIEW_KEY, "T-1", -5))
            .unwrap();
        fx.submit("T-1");
        fx.fake.release(4000 + n, Some(0));
        fx.svc.tick();
    }
    assert_eq!(fx.svc.status()["finished"].as_array().unwrap().len(), 20);
}

fn restarted(fx: &Fx) -> (Arc<FakeCmd>, Arc<ReviewService>) {
    let fake = Arc::new(FakeCmd::new());
    fake.hold_detached();
    let svc = Fx::service(&fx.store, &fake, &fx.hub, fx.dir.path());
    (fake, svc)
}

#[test]
fn a_running_job_is_reattached_after_a_restart_by_pid_and_start_time() {
    let fx = Fx::new();
    fx.card("T-1");
    fx.fake.on("ps -o lstart= -p 4000", CmdOutput::ok(STARTED));
    fx.submit("T-1");
    let (fake, svc) = restarted(&fx);
    // One look at the process in `restore`, one in the tick, then it is gone.
    fake.once("ps -o lstart= -p 4000", CmdOutput::ok(STARTED));
    fake.once("ps -o lstart= -p 4000", CmdOutput::ok(STARTED));
    fake.on("ps -o lstart= -p 4000", CmdOutput::fail(1, ""));
    svc.restore();
    svc.tick();
    assert_eq!(fx.jobs(), [("T-1".into(), true, None)]);
    assert_eq!(svc.status()["running"][0]["pid"], 4000);
    assert!(fake.calls().iter().all(|c| !c.starts_with("/opt/kanbot")));
    // The process ends: the next tick finishes the job; the run still counts.
    svc.tick();
    assert!(fx.jobs().is_empty());
    assert_eq!(fx.runs("T-1"), 1);
}

#[test]
fn a_reused_pid_or_a_missing_start_time_with_no_process_is_not_the_review() {
    let fx = Fx::new();
    for id in ["T-1", "T-2"] {
        fx.card(id);
    }
    fx.set(&[("max_reviewers", 2)]);
    fx.fake.on("ps -o lstart= -p 4000", CmdOutput::ok(STARTED));
    fx.submit("T-1");
    fx.submit("T-2"); // pid 4001: no ps answer, so no start time is recorded
    let (fake, svc) = restarted(&fx);
    fake.on(
        "ps -o lstart= -p 4000",
        CmdOutput::ok("Tue Jan  1 00:00:00 2030\n"),
    );
    fake.on("ps -o lstart= -p 4001", CmdOutput::fail(1, ""));
    svc.restore();
    assert!(fx.jobs().is_empty());
}

#[test]
fn queued_jobs_resume_in_order_and_stale_ones_are_dropped() {
    let fx = Fx::new();
    for id in ["T-1", "T-2", "T-3", "T-4", "T-5"] {
        fx.card(id);
    }
    fx.set(&[("automation_paused", 1)]);
    for id in ["T-1", "T-2", "T-3", "T-4"] {
        fx.submit(id);
    }
    fx.set(&[("automation_paused", 0)]);
    // T-1's card is archived, T-2's job is eight days old.
    fx.store
        .write(|tx| {
            task_ops::archive(tx, "T-1", true, "tester", None)?;
            tx.execute(
                "UPDATE command_jobs SET queued_at='2000-01-01T00:00:00+00:00' WHERE task_id='T-2'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    let (fake, svc) = restarted(&fx);
    svc.restore();
    assert_eq!(
        fake.calls()
            .iter()
            .filter(|c| c.starts_with("/opt/kanbot"))
            .count(),
        1
    );
    assert_eq!(
        fx.jobs(),
        [("T-3".into(), true, None), ("T-4".into(), false, Some(1))]
    );
    assert!(
        fake.calls()
            .contains(&"/opt/kanbot review T-3 button".to_string())
    );
}

#[test]
fn status_lists_running_and_queued_jobs() {
    let fx = Fx::new();
    for id in ["T-1", "T-2"] {
        fx.card(id);
    }
    fx.submit("T-1");
    fx.submit("T-2");
    let st = fx.svc.status();
    assert_eq!(st["running"][0]["task_id"], "T-1");
    assert_eq!(st["running"][0]["rule"], "review");
    assert_eq!(st["queued"][0]["task_id"], "T-2");
    assert_eq!(st["orphaned"], json!([]));
}
