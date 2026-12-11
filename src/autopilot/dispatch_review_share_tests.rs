//! When the status line says `waiting for N queued review(s) first` (T-616, docs/BEHAVIOR.md,
//! A.1.6): only when the queued reviews' share of the paced cap is what refused a card, the
//! board cap and the slots held for high-priority projects alike.

use super::tests::{answer_creates, enabled, se_list};
use super::usage_tests::{answer, board, queue_review, read};
use super::*;
use crate::autopilot::testutil::Fixture;
use crate::domain::worker::WorkerState;
use crate::store::projects::{self, ProjectPatch};

#[test]
fn a_cap_full_of_running_workers_does_not_blame_the_queued_reviews() {
    let f = board();
    // One worker burnt 20 % in 2 h: a cap of 2 agents. A second worker then fills it.
    let one = f.card_in("demo", "one", "in_progress", "normal");
    f.worker(&one, "demo", WorkerState::Running, Some("/wt/one"));
    read(&f, answer(20.0, 3 * 3600, 10.0));
    let two = f.card_in("demo", "two", "in_progress", "normal");
    f.worker(&two, "demo", WorkerState::Running, Some("/wt/two"));
    let a = f.card_in("demo", "a", "approved", "normal");
    let reviewed = f.card_in("demo", "rev", "testing", "normal");
    queue_review(&f, &reviewed);
    let r = run_dispatch(&f.ctx);
    assert_eq!(f.status(&a), "approved");
    assert!(!r.result.contains("queued review"), "{}", r.result);
}

#[test]
fn a_slot_held_for_a_high_project_names_the_queued_reviews_when_they_took_it() {
    let f = Fixture::new();
    enabled(&f);
    f.settings(&[("max_workers_total", 4), ("max_workers_per_project", 4)]);
    let demo = f.project("demo", "normal");
    // A high-priority project that runs nothing and may run nothing holds a slot.
    let hot = f.project("hot", "high");
    f.ctx
        .store
        .write(|tx| {
            projects::update(
                tx,
                "hot",
                &ProjectPatch {
                    max_workers: Some(Some(0)),
                    ..Default::default()
                },
            )?;
            Ok(())
        })
        .unwrap();
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&demo, "se-demo"), (&hot, "se-hot")]),
    );
    answer_creates(&f);
    // Cap 2, no worker running, one review queued: a total of 1 for the workers, which
    // the held slot takes; without the review's share the card would have started.
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    read(&f, answer(20.0, 3 * 3600, 10.0));
    f.ctx
        .store
        .write(|tx| {
            tx.execute("DELETE FROM workers", [])?;
            Ok(())
        })
        .unwrap();
    f.card_in("hot", "h", "approved", "normal");
    let a = f.card_in("demo", "a", "approved", "normal");
    let reviewed = f.card_in("demo", "rev", "testing", "normal");
    queue_review(&f, &reviewed);
    let r = run_dispatch(&f.ctx);
    assert_eq!(f.status(&a), "approved");
    assert_eq!(
        r.result,
        "waiting for 1 queued review(s) first; usage: 5-hour usage on course for 50% at \
         the reset (hold 90%, burn 10.0%/h): at most 2 of 4 agents"
    );
}

#[test]
fn a_full_first_project_still_names_the_reviews_that_kept_a_later_one_waiting() {
    let f = Fixture::new();
    enabled(&f);
    f.settings(&[("max_workers_total", 4), ("max_workers_per_project", 4)]);
    let demo = f.project("demo", "normal");
    let other = f.project("other", "normal");
    f.ctx
        .store
        .write(|tx| {
            projects::update(
                tx,
                "demo",
                &ProjectPatch {
                    max_workers: Some(Some(1)),
                    ..Default::default()
                },
            )?;
            Ok(())
        })
        .unwrap();
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&demo, "se-demo"), (&other, "se-other")]),
    );
    answer_creates(&f);
    // Cap 2, one worker on `demo` (full at 1), one review queued: a total of 1. The `demo`
    // card comes first and the board cap refuses it; at a total of 2 `demo` is still full,
    // but the `other` card would have started, so the review is what keeps it waiting.
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    read(&f, answer(20.0, 3 * 3600, 10.0));
    let d = f.card_in("demo", "d", "approved", "high");
    let o = f.card_in("other", "o", "approved", "normal");
    let reviewed = f.card_in("demo", "rev", "testing", "normal");
    queue_review(&f, &reviewed);
    let r = run_dispatch(&f.ctx);
    assert_eq!(
        (f.status(&d), f.status(&o)),
        ("approved".into(), "approved".into())
    );
    assert!(
        r.result
            .starts_with("waiting for 1 queued review(s) first; usage: "),
        "{}",
        r.result
    );
}
