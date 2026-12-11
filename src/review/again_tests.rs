use chrono::{DateTime, Duration, Utc};

use super::*;
use crate::domain::actor::REVIEW_ACTOR;
use crate::review::fixture::{Fx, Github, head_json};
use crate::store::{history, settings as store_settings, task_ops};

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
