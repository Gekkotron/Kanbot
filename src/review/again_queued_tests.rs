use chrono::{DateTime, Duration, Utc};

use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::retry::retry_delay_secs;
use crate::review::Mode;
use crate::review::again::{AGAIN_DUE_KEY, AGAIN_HEAD_KEY, AGAIN_KEY, AGAIN_MAX, again_delay_secs};
use crate::review::fixture::{Fx, Github};
use crate::store::{command_ops, history, task_ops};

const PASS: &str = r#"[{"name":"ci","state":"SUCCESS","bucket":"pass"}]"#;
const LATER: &str = "the run asked to try again later (exit 75)";
const SPAWN: &str = "the review process could not be started";

fn again(fx: &Fx, secs: i64) -> Vec<String> {
    let at: DateTime<Utc> = Utc::now() + Duration::seconds(secs);
    fx.svc.try_again_ended_runs_at(at)
}

fn review_comments(fx: &Fx, id: &str) -> Vec<String> {
    fx.store
        .read(|c| history::for_task(c, id, None))
        .unwrap()
        .into_iter()
        .filter(|r| r.actor == REVIEW_ACTOR && r.action == "comment")
        .filter_map(|r| r.comment)
        .collect()
}

fn anchors(fx: &Fx, key: &str, id: &str) -> Vec<String> {
    fx.store
        .read(|c| command_ops::firings(c, key, Some(id)))
        .unwrap()
        .into_iter()
        .map(|(_, anchor, _)| anchor)
        .collect()
}

fn autos(fx: &Fx, id: &str) -> usize {
    let want = format!("/opt/kanbot review {id} auto");
    fx.spawned().iter().filter(|c| **c == want).count()
}

/// A Testing card whose auto run (pid 4000) ended "try again later", and another card's
/// review (pid 4001) holding the only reviewer slot: retry 1 is queued, then the queue
/// tries to start it with the process missing once.
fn queued_retry_whose_spawn_fails(fx: &Fx) -> (String, Github) {
    let (id, gh) = fx.swept_card(PASS, "aaa");
    fx.svc.submit(&id, "default", "a card", Mode::Auto).unwrap();
    fx.fake.release(4000, Some(75));
    fx.svc.tick();
    assert!(again(fx, 0).is_empty(), "reads the PR head");
    fx.card("T-9");
    fx.submit("T-9");
    assert_eq!(again(fx, 10 * 60 + 5), std::slice::from_ref(&id));
    assert_eq!(
        review_comments(fx, &id),
        [format!("review: trying again (1) after: {LATER}")]
    );
    assert!(fx.jobs().iter().any(|(j, running, _)| *j == id && !running));
    fx.fake.missing_once("/opt/kanbot");
    fx.fake.release(4001, Some(0));
    fx.svc.tick();
    assert_eq!(autos(fx, &id), 2, "the queue tried to start the retry");
    assert!(fx.jobs().is_empty());
    (id, gh)
}

#[test]
fn a_queued_retry_whose_spawn_fails_stays_scheduled() {
    let fx = Fx::new();
    let (id, _gh) = queued_retry_whose_spawn_fails(&fx);
    let stay = fx.task(&id).moved_at;
    assert_eq!(fx.task(&id).status, "testing");
    assert_eq!(anchors(&fx, AGAIN_DUE_KEY, &id), [format!("{stay}|spawn")]);
    assert_eq!(
        anchors(&fx, AGAIN_HEAD_KEY, &id),
        ["aaa"],
        "the head is kept"
    );
    assert_eq!(anchors(&fx, AGAIN_KEY, &id), [format!("{stay}#u1")]);
    // Retry 2 of the uncapped stay waits its own back-off, counted from the failure.
    assert!(again(&fx, retry_delay_secs(2) - 60).is_empty());
    assert_eq!(autos(&fx, &id), 2);
    assert_eq!(
        again(&fx, retry_delay_secs(2) + 5),
        std::slice::from_ref(&id)
    );
    assert_eq!(autos(&fx, &id), 3);
    assert_eq!(
        review_comments(&fx, &id),
        [
            format!("review: trying again (1) after: {LATER}"),
            format!("review: trying again (2) after: {SPAWN}")
        ]
    );
}

#[test]
fn a_queued_retry_whose_spawn_fails_is_not_tried_on_another_head() {
    let fx = Fx::new();
    let (id, gh) = queued_retry_whose_spawn_fails(&fx);
    gh.head(crate::review::fixture::head_json("bbb", "MERGEABLE"));
    assert!(again(&fx, again_delay_secs(2) + 5).is_empty());
    assert_eq!(autos(&fx, &id), 2);
    assert!(anchors(&fx, AGAIN_DUE_KEY, &id).is_empty());
}

#[test]
fn a_queued_review_that_cannot_start_after_its_card_left_testing_is_dropped() {
    let fx = Fx::new();
    let (id, _gh) = fx.swept_card(PASS, "aaa");
    fx.card("T-9");
    fx.submit("T-9");
    fx.svc.submit(&id, "default", "a card", Mode::Auto).unwrap();
    fx.store
        .write(|tx| task_ops::move_to(tx, &id, "blocked", "someone", None, None, None))
        .unwrap();
    fx.fake.missing_once("/opt/kanbot");
    fx.fake.release(4000, Some(0));
    fx.svc.tick();
    assert!(fx.jobs().is_empty());
    assert!(anchors(&fx, AGAIN_DUE_KEY, &id).is_empty());
    // A person's review that cannot start is not tried again either.
    fx.card("T-10");
    fx.card("T-11");
    fx.submit("T-10");
    fx.submit("T-11");
    fx.fake.missing_once("/opt/kanbot");
    fx.fake.release(4001, Some(0));
    fx.svc.tick();
    assert!(anchors(&fx, AGAIN_DUE_KEY, "T-11").is_empty());
}

/// T-733 upgrade note: a stay recorded by a build before T-599 has only `<moved_at>#<k>`
/// rows, no `#u1`, so a spawn failure of that stay (here an exit-75 retry the old build had
/// queued) is permanent: after 3 legacy rows it gives up at once.
#[test]
fn a_legacy_stay_spawn_failure_gives_up_after_three_legacy_rows() {
    let fx = Fx::new();
    let (id, _gh) = fx.swept_card(PASS, "aaa");
    fx.svc.submit(&id, "default", "a card", Mode::Auto).unwrap();
    fx.fake.release(4000, Some(75));
    fx.svc.tick();
    let stay = fx.task(&id).moved_at;
    fx.store
        .write(|tx| {
            for k in 1..=AGAIN_MAX {
                command_ops::record_firing(tx, AGAIN_KEY, &id, &format!("{stay}#{k}"))?;
            }
            command_ops::forget_firing(tx, AGAIN_DUE_KEY, &id, &format!("{stay}|75"))?;
            command_ops::record_firing(tx, AGAIN_DUE_KEY, &id, &format!("{stay}|spawn"))
        })
        .unwrap();
    assert!(again(&fx, 3600).is_empty());
    assert_eq!(autos(&fx, &id), 1, "no retry was started");
    assert!(anchors(&fx, AGAIN_DUE_KEY, &id).is_empty());
    assert_eq!(
        review_comments(&fx, &id),
        [format!(
            "review: tried again 3 times, still not reviewed (last: {SPAWN}): click Review & \
merge to try again"
        )]
    );
}
