use std::sync::Arc;

use serde_json::Value;

use super::*;
use crate::ext::FakeCmd;
use crate::ext::cmd::CmdOutput;
use crate::review::fixture::Fx;
use crate::review::queue::ReviewService;
use crate::store::history;

fn restarted(fx: &Fx) -> (Arc<FakeCmd>, Arc<ReviewService>) {
    let fake = Arc::new(FakeCmd::new());
    fake.hold_detached();
    let svc = Fx::service(&fx.store, &fake, &fx.hub, fx.dir.path());
    (fake, svc)
}

/// Restarted, and `ps` finds no process with the recorded pid: the review is lost.
fn restarted_lost(fx: &Fx) -> (Arc<FakeCmd>, Arc<ReviewService>) {
    let (fake, svc) = restarted(fx);
    fake.on("ps -o lstart=", CmdOutput::fail(1, ""));
    (fake, svc)
}

fn comments(fx: &Fx, id: &str) -> Vec<String> {
    fx.store
        .read(|c| history::for_task(c, id, None))
        .unwrap()
        .into_iter()
        .filter(|r| r.action == "comment" && r.actor == REVIEW_ACTOR)
        .filter_map(|r| r.comment)
        .collect()
}

fn ctx_of(fx: &Fx, id: &str) -> Value {
    let job = fx
        .store
        .read(|c| command_ops::get_job(c, REVIEW_KEY, id))
        .unwrap()
        .unwrap();
    serde_json::from_str(&job.ctx).unwrap()
}

#[test]
fn a_lost_review_of_a_testing_card_is_queued_again_once() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    fx.submit(&id);
    assert_eq!(fx.runs(&id), 1);
    let (fake, svc) = restarted_lost(&fx);
    svc.restore();
    // Queued again, then started by the drain: the run count is what it was.
    assert_eq!(fx.jobs(), [(id.clone(), true, None)]);
    assert_eq!(fx.runs(&id), 1);
    assert_eq!(ctx_of(&fx, &id)["requeued"], true);
    assert_eq!(ctx_of(&fx, &id)["mode"], "button");
    assert_eq!(comments(&fx, &id), [REQUEUED_COMMENT]);
    assert!(
        fake.calls()
            .contains(&format!("/opt/kanbot review {id} button"))
    );
    // Lost a second time: it is dropped.
    let (fake2, svc2) = restarted_lost(&fx);
    svc2.restore();
    assert!(fx.jobs().is_empty());
    assert_eq!(comments(&fx, &id).len(), 1);
    assert!(fake2.calls().iter().all(|c| !c.starts_with("/opt/kanbot")));
}

#[test]
fn the_requeue_is_visible_in_the_row_before_the_drain() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    fx.submit(&id);
    let row = fx
        .store
        .read(|c| command_ops::get_job(c, REVIEW_KEY, &id))
        .unwrap()
        .unwrap();
    assert!(requeue_lost(&fx.store, &fx.svc.att_dir, &row));
    let row = fx
        .store
        .read(|c| command_ops::get_job(c, REVIEW_KEY, &id))
        .unwrap()
        .unwrap();
    assert!(!row.running);
    assert_eq!(
        (row.pid, row.proc_start, row.started_at),
        (None, None, None)
    );
    assert_eq!(fx.runs(&id), 0);
}

#[test]
fn a_job_already_requeued_once_is_dropped() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    fx.submit(&id);
    fx.store
        .write(|tx| {
            tx.execute(
                "UPDATE command_jobs SET ctx='{\"mode\":\"button\",\"requeued\":true}'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    let (fake, svc) = restarted_lost(&fx);
    svc.restore();
    assert!(fx.jobs().is_empty());
    assert!(comments(&fx, &id).is_empty());
    assert!(fake.calls().iter().all(|c| !c.starts_with("/opt/kanbot")));
}

#[test]
fn a_card_no_longer_in_testing_or_archived_drops_the_job() {
    let fx = Fx::new();
    let moved = fx.pr_card("testing");
    let archived = fx.pr_card("testing");
    fx.set(&[("max_reviewers", 2)]);
    fx.submit(&moved);
    fx.submit(&archived);
    fx.store
        .write(|tx| {
            task_ops::move_to(tx, &moved, "done", "tester", None, None, None)?;
            task_ops::archive(tx, &archived, true, "tester", None)
        })
        .unwrap();
    let (fake, svc) = restarted_lost(&fx);
    svc.restore();
    assert!(fx.jobs().is_empty());
    assert!(fake.calls().iter().all(|c| !c.starts_with("/opt/kanbot")));
}

#[test]
fn a_live_process_is_still_reattached() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    fx.fake.on(
        "ps -o lstart= -p 4000",
        CmdOutput::ok(crate::review::fixture::STARTED),
    );
    fx.submit(&id);
    let (fake, svc) = restarted(&fx);
    fake.once(
        "ps -o lstart= -p 4000",
        CmdOutput::ok(crate::review::fixture::STARTED),
    );
    svc.restore();
    assert_eq!(fx.jobs(), [(id.clone(), true, None)]);
    assert!(comments(&fx, &id).is_empty());
    assert!(fake.calls().iter().all(|c| !c.starts_with("/opt/kanbot")));
}

#[test]
fn a_lost_fix_is_dropped_not_queued_again() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    fx.svc
        .submit(&id, "default", "a card", crate::review::Mode::Fix)
        .unwrap();
    let (_fake, svc) = restarted_lost(&fx);
    svc.restore();
    assert!(fx.jobs().is_empty());
    assert!(comments(&fx, &id).is_empty());
}
