use chrono::{DateTime, Duration, Utc};

use super::*;
use crate::domain::actor::REVIEW_ACTOR;
use crate::review::fixture::{Fx, Github, head_json};
use crate::review::queue::Submitted;
use crate::store::{command_ops, history, settings as store_settings, task_ops};

const PASS: &str = r#"[{"name":"ci","state":"SUCCESS","bucket":"pass"}]"#;
const LATER: &str = "the run asked to try again later (exit 75)";

fn later(secs: i64) -> DateTime<Utc> {
    Utc::now() + Duration::seconds(secs)
}

fn again(fx: &Fx, secs: i64) -> Vec<String> {
    fx.svc.try_again_ended_runs_at(later(secs))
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

fn autos(fx: &Fx, id: &str) -> usize {
    let want = format!("/opt/kanbot review {id} auto");
    fx.spawned().iter().filter(|c| **c == want).count()
}

/// A Testing card of an Auto-merge project whose auto review is running (pid 4000).
fn auto_running(fx: &Fx) -> (String, Github) {
    let (id, gh) = fx.swept_card(PASS, "aaa");
    fx.svc.submit(&id, "default", "a card", Mode::Auto).unwrap();
    (id, gh)
}

/// The running review (process `pid`) ends with `rc`.
fn end(fx: &Fx, pid: u32, rc: i32) {
    fx.fake.release(pid, Some(rc));
    fx.svc.tick();
}

fn move_card(fx: &Fx, id: &str, to: &str) {
    fx.store
        .write(|tx| task_ops::move_to(tx, id, to, "someone", None, None, None))
        .unwrap();
}

fn pause(fx: &Fx, on: bool) {
    fx.store
        .write(|tx| store_settings::update_settings(tx, &[("automation_paused", i64::from(on))]))
        .unwrap();
}

#[test]
fn delays_double_from_ten_minutes() {
    let mins: Vec<i64> = (1..=AGAIN_MAX).map(|k| again_delay_secs(k) / 60).collect();
    assert_eq!(mins, [10, 20, 40]);
}

#[test]
fn an_auto_run_that_ends_try_again_later_is_queued_again_after_ten_minutes() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    end(&fx, 4000, 75);
    assert!(again(&fx, 0).is_empty());
    assert!(again(&fx, 9 * 60).is_empty());
    assert_eq!(autos(&fx, &id), 1);
    assert_eq!(again(&fx, 10 * 60 + 5), std::slice::from_ref(&id));
    assert_eq!(autos(&fx, &id), 2);
    assert_eq!(
        review_comments(&fx, &id),
        [format!("review: trying again (1 of 3) after: {LATER}")]
    );
    // Nothing more while that run goes.
    assert!(again(&fx, 3600).is_empty());
    assert_eq!(autos(&fx, &id), 2);
}

#[test]
fn a_crashed_auto_run_is_queued_again_with_its_reviewer() {
    let fx = Fx::new();
    let (id, _gh) = fx.swept_card(PASS, "aaa");
    fx.svc
        .submit_with_reviewer(
            &id,
            "default",
            "a card",
            Mode::Auto,
            false,
            Some(crate::domain::provider::Provider::Codex),
        )
        .unwrap();
    end(&fx, 4000, 1);
    again(&fx, 0);
    assert_eq!(again(&fx, 10 * 60 + 5), std::slice::from_ref(&id));
    assert_eq!(
        review_comments(&fx, &id),
        ["review: trying again (1 of 3) after: the review run crashed (exit 1)"]
    );
    let env: Vec<String> = fx
        .fake
        .specs()
        .iter()
        .filter(|s| s.program == "/opt/kanbot")
        .nth(1)
        .unwrap()
        .env
        .iter()
        .map(|(k, v)| format!("{}={}", k.to_string_lossy(), v.to_string_lossy()))
        .collect();
    assert!(env.iter().any(|e| e == "KANBAN_REVIEWER=codex"), "{env:?}");
}

#[test]
fn the_backoff_grows_and_a_spent_budget_asks_for_a_click_once() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    for k in 1..=AGAIN_MAX {
        end(&fx, 4000 + k - 1, 75);
        again(&fx, 0);
        let delay = again_delay_secs(k);
        assert!(again(&fx, delay - 60).is_empty(), "retry {k} too early");
        assert_eq!(
            again(&fx, delay + 5),
            std::slice::from_ref(&id),
            "retry {k}"
        );
    }
    assert_eq!(autos(&fx, &id), 1 + AGAIN_MAX as usize);
    end(&fx, 4000 + AGAIN_MAX, 75);
    assert!(again(&fx, 0).is_empty());
    assert!(again(&fx, 6 * 3600).is_empty());
    assert_eq!(autos(&fx, &id), 1 + AGAIN_MAX as usize);
    let said = review_comments(&fx, &id);
    assert_eq!(said.len(), AGAIN_MAX as usize + 1);
    assert_eq!(
        said[2],
        format!("review: trying again (3 of 3) after: {LATER}")
    );
    assert_eq!(
        said[3],
        format!(
            "review: tried again 3 times, still not reviewed (last: {LATER}): click Review & \
merge to try again"
        )
    );
}

#[test]
fn a_card_that_left_testing_is_not_tried_again_even_when_it_comes_back() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    end(&fx, 4000, 75);
    again(&fx, 0);
    move_card(&fx, &id, "in_progress");
    assert!(again(&fx, 3600).is_empty());
    move_card(&fx, &id, "testing");
    assert!(again(&fx, 7200).is_empty());
    assert_eq!(autos(&fx, &id), 1);
    assert!(review_comments(&fx, &id).is_empty());
}

#[test]
fn a_new_head_is_not_tried_again() {
    let fx = Fx::new();
    let (id, gh) = auto_running(&fx);
    end(&fx, 4000, 75);
    again(&fx, 0);
    gh.head(head_json("bbb", "MERGEABLE"));
    assert!(again(&fx, 3600).is_empty());
    assert!(again(&fx, 7200).is_empty());
    assert_eq!(autos(&fx, &id), 1);
}

#[test]
fn a_paused_board_tries_nothing_until_it_resumes() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    end(&fx, 4000, 75);
    again(&fx, 0);
    pause(&fx, true);
    assert!(again(&fx, 3600).is_empty());
    assert_eq!(autos(&fx, &id), 1);
    pause(&fx, false);
    assert_eq!(again(&fx, 3600), std::slice::from_ref(&id));
}

#[test]
fn a_button_run_a_clean_end_or_a_block_is_not_tried_again() {
    let fx = Fx::new();
    let (id, _gh) = fx.swept_card(PASS, "aaa");
    fx.submit(&id);
    end(&fx, 4000, 75);
    assert!(again(&fx, 3600).is_empty());
    fx.svc.submit(&id, "default", "a card", Mode::Auto).unwrap();
    end(&fx, 4001, 0);
    assert!(again(&fx, 3600).is_empty());
    fx.svc.submit(&id, "default", "a card", Mode::Auto).unwrap();
    fx.store
        .write(|tx| {
            task_ops::move_to(
                tx,
                &id,
                "blocked",
                REVIEW_ACTOR,
                Some("review: fix round 1 failed"),
                None,
                None,
            )
        })
        .unwrap();
    end(&fx, 4002, 1);
    assert!(again(&fx, 3600).is_empty());
    assert_eq!(fx.spawned().len(), 3);
}

#[test]
fn a_clean_run_in_between_forgets_the_pending_retry() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    end(&fx, 4000, 75);
    again(&fx, 0);
    // A person clicks Review & merge before the retry is due; it ends well.
    fx.svc.submit_by_hand(&fx.task(&id)).unwrap();
    assert!(again(&fx, 3600).is_empty(), "waits while a review runs");
    end(&fx, 4001, 0);
    assert!(again(&fx, 7200).is_empty());
    assert_eq!(autos(&fx, &id), 1);
}

#[test]
fn a_project_that_turned_auto_merge_off_is_not_tried_again() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    end(&fx, 4000, 75);
    again(&fx, 0);
    fx.auto_merge(false);
    assert!(again(&fx, 3600).is_empty());
    fx.auto_merge(true);
    assert!(again(&fx, 7200).is_empty(), "the pending retry was dropped");
    assert_eq!(autos(&fx, &id), 1);
}

fn retries_recorded(fx: &Fx, id: &str) -> Vec<String> {
    fx.store
        .read(|c| command_ops::firings(c, AGAIN_KEY, Some(id)))
        .unwrap()
        .into_iter()
        .map(|(_, anchor, _)| anchor)
        .collect()
}

#[test]
fn a_crash_loop_that_spends_the_run_budget_announces_no_retry() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    // Each crash counts as a run: the first run and two retries spend the budget of 3.
    for k in 1..AGAIN_MAX {
        end(&fx, 4000 + k - 1, 1);
        again(&fx, 0);
        assert_eq!(
            again(&fx, again_delay_secs(k) + 5),
            std::slice::from_ref(&id)
        );
    }
    end(&fx, 4000 + AGAIN_MAX - 1, 1);
    again(&fx, 0);
    assert!(again(&fx, again_delay_secs(AGAIN_MAX) + 5).is_empty());
    assert_eq!(fx.task(&id).status, "blocked");
    assert_eq!(autos(&fx, &id), AGAIN_MAX as usize);
    let said = review_comments(&fx, &id);
    assert_eq!(said.len(), AGAIN_MAX as usize - 1, "{said:?}");
    assert!(!said.iter().any(|s| s.contains("(3 of 3)")), "{said:?}");
    assert_eq!(retries_recorded(&fx, &id).len(), AGAIN_MAX as usize - 1);
}

#[test]
fn only_a_submitted_retry_is_announced_and_uses_its_slot() {
    let fx = Fx::new();
    let (id, _gh) = fx.swept_card(PASS, "aaa");
    let stay = fx.task(&id).moved_at;
    for outcome in [
        Submitted::AlreadyQueued,
        Submitted::AlreadyRunning,
        Submitted::MaxRuns(3),
    ] {
        assert!(
            !fx.svc
                .announce_retry(&id, &stay, 1, LATER, outcome)
                .unwrap()
        );
    }
    assert!(review_comments(&fx, &id).is_empty());
    assert!(retries_recorded(&fx, &id).is_empty());
    assert!(
        fx.svc
            .announce_retry(&id, &stay, 1, LATER, Submitted::Queued)
            .unwrap()
    );
    assert!(
        fx.svc
            .announce_retry(&id, &stay, 2, LATER, Submitted::Started)
            .unwrap()
    );
    assert_eq!(
        review_comments(&fx, &id),
        [
            format!("review: trying again (1 of 3) after: {LATER}"),
            format!("review: trying again (2 of 3) after: {LATER}")
        ]
    );
    assert_eq!(
        retries_recorded(&fx, &id),
        [format!("{stay}#1"), format!("{stay}#2")]
    );
}

#[test]
fn a_retry_whose_spawn_fails_uses_its_slot_silently_and_waits_the_next_delay() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    let stay = fx.task(&id).moved_at;
    end(&fx, 4000, 75);
    assert!(again(&fx, 0).is_empty(), "reads the PR head");
    let runs = fx.runs(&id);
    fx.fake.missing_once("/opt/kanbot");
    let failed = 10 * 60 + 5;
    assert!(again(&fx, failed).is_empty());
    assert_eq!(autos(&fx, &id), 2, "the retry tried to start");
    assert!(review_comments(&fx, &id).is_empty());
    assert_eq!(retries_recorded(&fx, &id), [format!("{stay}#1")]);
    assert_eq!(fx.runs(&id), runs);
    assert!(fx.jobs().is_empty());
    let due = fx
        .store
        .read(|c| command_ops::firings(c, AGAIN_DUE_KEY, Some(&id)))
        .unwrap();
    assert_eq!(due.len(), 1, "the run stays due");
    // Retry 2 waits its own delay, counted from the failure.
    assert!(again(&fx, failed + 60).is_empty());
    assert!(again(&fx, failed + again_delay_secs(2) - 60).is_empty());
    assert_eq!(autos(&fx, &id), 2);
    assert_eq!(
        again(&fx, failed + again_delay_secs(2) + 5),
        std::slice::from_ref(&id)
    );
    assert_eq!(autos(&fx, &id), 3);
    assert_eq!(
        review_comments(&fx, &id),
        [format!("review: trying again (2 of 3) after: {SPAWN}")]
    );
    assert_eq!(
        retries_recorded(&fx, &id),
        [format!("{stay}#1"), format!("{stay}#2")]
    );
}

const SPAWN: &str = "the review process could not be started";

#[test]
fn a_spawn_that_keeps_failing_gives_up_after_the_retries() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    end(&fx, 4000, 75);
    again(&fx, 0);
    fx.fake.missing("/opt/kanbot");
    let views = || {
        fx.fake
            .calls()
            .iter()
            .filter(|c| c.contains("pr view"))
            .count()
    };
    let viewed = views();
    // A sweep every minute for three hours.
    for m in 1..=180 {
        assert!(again(&fx, m * 60).is_empty(), "minute {m}");
    }
    assert_eq!(autos(&fx, &id), 1 + AGAIN_MAX as usize);
    assert_eq!(
        views() - viewed,
        AGAIN_MAX as usize,
        "a head read per retry"
    );
    assert_eq!(
        review_comments(&fx, &id),
        [format!(
            "review: tried again 3 times, still not reviewed (last: {SPAWN}): click Review & \
merge to try again"
        )]
    );
    let due = fx
        .store
        .read(|c| command_ops::firings(c, AGAIN_DUE_KEY, Some(&id)))
        .unwrap();
    assert!(due.is_empty(), "{due:?}");
}
