use super::*;
use crate::ext::cmd::CmdOutput;
use crate::review::fixture::{Fx, STARTED};
use crate::store::tasks;
use crate::store::workers::NewWorker;

fn task(fx: &Fx, id: &str) -> Task {
    fx.store
        .read(|c| tasks::get(c, &fx.svc.att_dir, id, Some(0)))
        .unwrap()
        .unwrap()
}

fn req(mode: Mode, force: bool) -> Request {
    Request {
        mode,
        force,
        brief: (mode == Mode::Fix).then(|| "Rename foo".to_string()),
        reviewer: None,
    }
}

fn refusal(fx: &Fx, id: &str, r: &Request) -> Option<String> {
    let t = task(fx, id);
    fx.store.read(|c| fx.svc.request_refusal(c, &t, r)).unwrap()
}

fn worker(fx: &Fx, id: &str) -> i64 {
    fx.store
        .write(|tx| workers::insert(tx, &NewWorker::claim(id, "default", "2026-12-09T10:00:00")))
        .unwrap()
}

#[test]
fn without_force_the_review_and_merge_rules_hold_for_every_mode() {
    let fx = Fx::new();
    let id = fx.pr_card("in_progress");
    for mode in [Mode::Button, Mode::ReviewOnly, Mode::Fix] {
        assert_eq!(
            refusal(&fx, &id, &req(mode, false)).as_deref(),
            Some("card must be in testing (is in_progress)")
        );
    }
    let busy = fx.pr_card("testing");
    fx.submit(&busy);
    assert_eq!(
        refusal(&fx, &busy, &req(Mode::ReviewOnly, false)).as_deref(),
        Some("a review is already queued or running for this card")
    );
}

#[test]
fn force_lifts_the_testing_rule_for_review_and_fix_but_not_for_a_merge() {
    let fx = Fx::new();
    for status in ["in_progress", "blocked", "uat"] {
        let id = fx.pr_card(status);
        assert_eq!(refusal(&fx, &id, &req(Mode::ReviewOnly, true)), None);
        assert_eq!(refusal(&fx, &id, &req(Mode::Fix, true)), None);
        assert_eq!(
            refusal(&fx, &id, &req(Mode::Button, true)),
            Some(format!(
                "merging needs the card in testing (is {status}); use Review only or Fix now"
            ))
        );
    }
}

#[test]
fn force_still_needs_a_pr_and_an_unarchived_card() {
    let fx = Fx::new();
    fx.card("T-9");
    assert_eq!(
        refusal(&fx, "T-9", &req(Mode::ReviewOnly, true)).as_deref(),
        Some("card has no PR (agent status or pr link)")
    );
    let id = fx.pr_card("blocked");
    fx.store
        .write(|tx| crate::store::task_ops::archive(tx, &id, true, "tester", None))
        .unwrap();
    assert_eq!(
        refusal(&fx, &id, &req(Mode::ReviewOnly, true)).as_deref(),
        Some("card is archived")
    );
}

#[test]
fn a_fix_is_refused_while_the_cards_worker_is_alive() {
    let fx = Fx::new();
    let id = fx.pr_card("in_progress");
    let w = worker(&fx, &id);
    assert_eq!(
        refusal(&fx, &id, &req(Mode::Fix, true)).as_deref(),
        Some(WORKER_ALIVE)
    );
    // A review only never pushes: the worker does not matter.
    assert_eq!(refusal(&fx, &id, &req(Mode::ReviewOnly, true)), None);
    // Its agent was seen gone: nobody else writes to the branch.
    fx.store
        .write(|tx| crate::store::worker_ops::set_gone_since(tx, w, Some("2026-12-09T10:05:00")))
        .unwrap();
    assert_eq!(refusal(&fx, &id, &req(Mode::Fix, true)), None);
}

#[test]
fn a_released_worker_does_not_stop_a_fix() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    let w = worker(&fx, &id);
    fx.store
        .write(|tx| {
            crate::store::worker_ops::release(tx, w, WorkerState::Done, "test", "now").map(|_| ())
        })
        .unwrap();
    assert_eq!(refusal(&fx, &id, &req(Mode::Fix, false)), None);
}

#[test]
fn a_fix_leaves_its_brief_and_starts_the_fix_mode() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    let (s, replaced) = fx
        .svc
        .submit_request(&task(&fx, &id), &req(Mode::Fix, false), true)
        .unwrap();
    assert_eq!((s, replaced), (Submitted::Started, None));
    assert_eq!(fx.spawned(), [format!("/opt/kanbot review {id} fix")]);
    let brief = pending_brief_path(&fx.svc.cfg.runs_dir, &id);
    assert_eq!(std::fs::read_to_string(brief).unwrap(), "Rename foo");
}

#[test]
fn force_replaces_a_running_review_by_stopping_its_process_group() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    fx.fake.on("ps -o lstart=", CmdOutput::ok(STARTED));
    fx.fake.on("kill", CmdOutput::ok(""));
    fx.submit(&id);
    assert_eq!(fx.runs(&id), 1);
    let (s, replaced) = fx
        .svc
        .submit_request(&task(&fx, &id), &req(Mode::ReviewOnly, true), true)
        .unwrap();
    assert_eq!((s, replaced), (Submitted::Started, Some(Replaced::Running)));
    assert!(fx.fake.calls().contains(&"kill -TERM -- -4000".to_string()));
    assert_eq!(
        fx.spawned(),
        [
            format!("/opt/kanbot review {id} button"),
            format!("/opt/kanbot review {id} review"),
        ]
    );
    assert_eq!(fx.jobs(), [(id.clone(), true, None)]);
    // The stopped run does not count; the new one does.
    assert_eq!(fx.runs(&id), 1);
}

#[test]
fn force_replaces_a_queued_review_without_killing_anything() {
    let fx = Fx::new();
    let a = fx.pr_card("testing");
    let b = fx.pr_card("blocked");
    fx.submit(&a);
    fx.svc
        .submit(&b, "default", "a card", Mode::ReviewOnly)
        .unwrap();
    assert_eq!(fx.jobs()[1], (b.clone(), false, Some(1)));
    let (s, replaced) = fx
        .svc
        .submit_request(&task(&fx, &b), &req(Mode::Fix, true), true)
        .unwrap();
    assert_eq!((s, replaced), (Submitted::Queued, Some(Replaced::Queued)));
    assert!(!fx.fake.calls().iter().any(|c| c.starts_with("kill")));
    let ctx: serde_json::Value = serde_json::from_str(
        &fx.store
            .read(|c| command_ops::get_job(c, REVIEW_KEY, &b))
            .unwrap()
            .unwrap()
            .ctx,
    )
    .unwrap();
    assert_eq!(ctx["mode"], "fix");
}

#[test]
fn a_review_started_before_a_restart_is_killed_only_when_proven_to_be_it() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    fx.fake.once("ps -o lstart=", CmdOutput::ok(STARTED));
    fx.submit(&id);
    // A new server: no handle, and the pid now belongs to another process.
    let fake = std::sync::Arc::new(crate::ext::FakeCmd::new());
    fake.on("ps -o lstart=", CmdOutput::ok("Tue Dec  9 11:00:00 2026\n"));
    let svc = Fx::service(&fx.store, &fake, &fx.hub, fx.dir.path());
    assert_eq!(svc.stop_job(&id).unwrap(), Some(Replaced::Running));
    assert!(!fake.calls().iter().any(|c| c.starts_with("kill")));
    assert!(fx.jobs().is_empty());
}

#[test]
fn stopping_a_card_with_no_job_does_nothing() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    assert_eq!(fx.svc.stop_job(&id).unwrap(), None);
}
