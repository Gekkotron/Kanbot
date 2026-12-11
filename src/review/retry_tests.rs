use chrono::Duration;

use super::*;
use crate::domain::time::parse_iso;
use crate::review::AUTO_KEY;
use crate::review::fixture::Fx;

const TIMEOUT: &str = "review: claude timed out";

pub(super) fn block(fx: &Fx, id: &str, actor: &str, comment: &str) {
    fx.store
        .write(|tx| task_ops::move_to(tx, id, "blocked", actor, Some(comment), None, None))
        .unwrap();
}

pub(super) fn rows(fx: &Fx, id: &str) -> Vec<HistoryRow> {
    fx.store.read(|c| history::for_task(c, id, None)).unwrap()
}

/// `mins` minutes after the card's latest block.
pub(super) fn after_block(fx: &Fx, id: &str, mins: i64) -> DateTime<Utc> {
    let r = rows(fx, id);
    let b = r.iter().rev().find(|r| is_move(r, "blocked")).unwrap();
    parse_iso(&b.ts).unwrap() + Duration::minutes(mins)
}

pub(super) fn status(fx: &Fx, id: &str) -> String {
    fx.store
        .read(|c| tasks::get_required(c, &fx.svc.att_dir, id, Some(0)))
        .unwrap()
        .status
}

fn retry_comments(fx: &Fx, id: &str) -> Vec<String> {
    rows(fx, id)
        .into_iter()
        .filter(|r| r.actor == REVIEW_ACTOR && is_move(r, "testing"))
        .filter_map(|r| r.comment)
        .collect()
}

fn give_ups(fx: &Fx, id: &str) -> Vec<String> {
    rows(fx, id)
        .into_iter()
        .filter(|r| r.action == "comment")
        .filter_map(|r| r.comment)
        .filter(|c| c.starts_with(GIVE_UP_PREFIX))
        .collect()
}

fn blocked_card(fx: &Fx) -> String {
    let id = fx.pr_card("testing");
    block(fx, &id, REVIEW_ACTOR, TIMEOUT);
    id
}

#[test]
fn nothing_happens_before_the_delay_and_the_review_starts_after() {
    let fx = Fx::new();
    let id = blocked_card(&fx);
    assert!(
        fx.svc
            .retry_transient_blocks_at(after_block(&fx, &id, 4))
            .is_empty()
    );
    assert_eq!(status(&fx, &id), "blocked");
    let moved = fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 5));
    assert_eq!(moved, std::slice::from_ref(&id));
    assert_eq!(status(&fx, &id), "testing");
    assert_eq!(fx.spawned(), [format!("/opt/kanbot review {id} button")]);
    assert_eq!(
        retry_comments(&fx, &id),
        ["review: retrying after a transient failure (claude timed out), attempt 1 of 5"]
    );
}

#[test]
fn the_checkout_failure_reason_keeps_its_detail() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    block(
        &fx,
        &id,
        REVIEW_ACTOR,
        "review: could not check out the PR branch: git fetch failed",
    );
    fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 5));
    assert_eq!(
        retry_comments(&fx, &id),
        [
            "review: retrying after a transient failure (could not check out the PR branch: git fetch failed), attempt 1"
        ]
    );
}

#[test]
fn a_branch_missing_on_the_remote_is_not_retried() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    block(
        &fx,
        &id,
        REVIEW_ACTOR,
        "review: the PR branch feat/x is missing on the remote: check the PR (closed with its \
branch deleted, or the wrong PR linked), re-link it, then move the card to Testing",
    );
    assert!(
        fx.svc
            .retry_transient_blocks_at(after_block(&fx, &id, 120))
            .is_empty()
    );
    assert_eq!(status(&fx, &id), "blocked");
    assert!(give_ups(&fx, &id).is_empty());
}

#[test]
fn an_older_missing_remote_ref_block_is_not_retried_either() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    block(
        &fx,
        &id,
        REVIEW_ACTOR,
        "review: could not check out the PR branch: git fetch failed: fatal: couldn't find \
remote ref refs/heads/fix/x",
    );
    assert!(
        fx.svc
            .retry_transient_blocks_at(after_block(&fx, &id, 120))
            .is_empty()
    );
    assert_eq!(status(&fx, &id), "blocked");
}

#[test]
fn network_and_auth_fetch_failures_stay_transient() {
    for detail in [
        "fatal: unable to access 'https://github.com/o/r/': Could not resolve host: github.com",
        "fatal: Authentication failed for 'https://github.com/o/r/'",
    ] {
        let fx = Fx::new();
        let id = fx.pr_card("testing");
        let comment =
            format!("review: could not check out the PR branch: git fetch failed: {detail}");
        block(&fx, &id, REVIEW_ACTOR, &comment);
        let moved = fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 5));
        assert_eq!(moved, std::slice::from_ref(&id), "{detail}");
    }
}

#[test]
fn a_timeout_of_another_provider_is_retried_too() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    block(&fx, &id, REVIEW_ACTOR, "review: codex timed out");
    fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 5));
    assert_eq!(
        retry_comments(&fx, &id),
        ["review: retrying after a transient failure (codex timed out), attempt 1 of 5"]
    );
    assert_eq!(status(&fx, &id), "testing");
}

#[test]
fn a_runner_outage_block_is_retried_too() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    block(
        &fx,
        &id,
        REVIEW_ACTOR,
        "review: CI never got a GitHub runner (runner outage) after 2 re-runs: memory",
    );
    fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 5));
    assert_eq!(
        retry_comments(&fx, &id),
        [
            "review: retrying after a transient failure (CI never got a GitHub runner (runner outage) after 2 re-runs: memory), attempt 1"
        ]
    );
    assert_eq!(status(&fx, &id), "testing");
}

#[test]
fn a_github_network_error_block_is_retried_too() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    block(
        &fx,
        &id,
        REVIEW_ACTOR,
        "review: network error: gh pr view failed: net/http: TLS handshake timeout",
    );
    assert!(
        fx.svc
            .retry_transient_blocks_at(after_block(&fx, &id, 4))
            .is_empty()
    );
    fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 5));
    assert_eq!(
        retry_comments(&fx, &id),
        [
            "review: retrying after a transient failure (network error: gh pr view failed: net/http: TLS handshake timeout), attempt 1"
        ]
    );
    assert_eq!(status(&fx, &id), "testing");
    assert_eq!(fx.spawned(), [format!("/opt/kanbot review {id} button")]);
}

#[test]
fn the_second_attempt_waits_ten_minutes() {
    let fx = Fx::new();
    let id = blocked_card(&fx);
    fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 5));
    fx.store
        .write(|tx| command_ops::delete_job(tx, REVIEW_KEY, &id))
        .unwrap();
    block(&fx, &id, REVIEW_ACTOR, TIMEOUT);
    assert!(
        fx.svc
            .retry_transient_blocks_at(after_block(&fx, &id, 9))
            .is_empty()
    );
    assert_eq!(
        fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 10)),
        std::slice::from_ref(&id)
    );
    assert!(retry_comments(&fx, &id)[1].ends_with("attempt 2 of 5"));
}

#[test]
fn after_five_retries_one_comment_says_it_gives_up() {
    let fx = Fx::new();
    let id = blocked_card(&fx);
    for _ in 0..5 {
        assert_eq!(
            fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 61)),
            std::slice::from_ref(&id)
        );
        fx.store
            .write(|tx| command_ops::delete_job(tx, REVIEW_KEY, &id))
            .unwrap();
        block(&fx, &id, REVIEW_ACTOR, TIMEOUT);
    }
    assert_eq!(retry_comments(&fx, &id).len(), 5);
    let late = after_block(&fx, &id, 600);
    assert!(fx.svc.retry_transient_blocks_at(late).is_empty());
    assert!(fx.svc.retry_transient_blocks_at(late).is_empty());
    assert_eq!(status(&fx, &id), "blocked");
    assert_eq!(
        give_ups(&fx, &id),
        [
            "review: still failing after automatic retries (claude timed out, 5 retries): move the card to Testing and click Review & merge to try again"
        ]
    );
}

#[test]
fn other_blocks_are_never_retried() {
    let fx = Fx::new();
    let merge = fx.pr_card("testing");
    block(&fx, &merge, REVIEW_ACTOR, "review: merge refused: x");
    let person = fx.pr_card("testing");
    block(&fx, &person, "tester", TIMEOUT);
    let spawned_before = fx.spawned().len();
    assert!(
        fx.svc
            .retry_transient_blocks_at(Utc::now() + Duration::days(1))
            .is_empty()
    );
    assert_eq!(status(&fx, &merge), "blocked");
    assert_eq!(status(&fx, &person), "blocked");
    assert_eq!(fx.spawned().len(), spawned_before);
}

#[test]
fn a_person_moving_the_card_starts_a_new_count() {
    let fx = Fx::new();
    let id = blocked_card(&fx);
    for _ in 0..2 {
        fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 61));
        fx.store
            .write(|tx| command_ops::delete_job(tx, REVIEW_KEY, &id))
            .unwrap();
        block(&fx, &id, REVIEW_ACTOR, TIMEOUT);
    }
    fx.store
        .write(|tx| {
            task_ops::move_to(tx, &id, "testing", "tester", None, None, None)?;
            task_ops::move_to(tx, &id, "blocked", REVIEW_ACTOR, Some(TIMEOUT), None, None)
        })
        .unwrap();
    fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 5));
    let last = retry_comments(&fx, &id).pop().unwrap();
    assert!(last.ends_with("attempt 1 of 5"), "{last}");
}

#[test]
fn paused_automation_retries_nothing() {
    let fx = Fx::new();
    let id = blocked_card(&fx);
    fx.set(&[("automation_paused", 1)]);
    assert!(
        fx.svc
            .retry_transient_blocks_at(after_block(&fx, &id, 61))
            .is_empty()
    );
    assert_eq!(status(&fx, &id), "blocked");
}

#[test]
fn the_run_budget_is_reset_for_the_retry() {
    let fx = Fx::new();
    let id = blocked_card(&fx);
    fx.store
        .write(|tx| command_ops::bump_runs(tx, REVIEW_KEY, &id, 3))
        .unwrap();
    fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 5));
    assert_eq!(status(&fx, &id), "testing");
    assert_eq!(fx.spawned(), [format!("/opt/kanbot review {id} button")]);
    assert_eq!(fx.runs(&id), 1);
}

#[test]
fn an_auto_merge_project_gets_an_auto_review_and_no_second_trigger() {
    let fx = Fx::new();
    fx.auto_merge(true);
    let id = blocked_card(&fx);
    fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 5));
    assert_eq!(fx.spawned(), [format!("/opt/kanbot review {id} auto")]);
    let task = fx
        .store
        .read(|c| tasks::get_required(c, &fx.svc.att_dir, &id, Some(0)))
        .unwrap();
    let fired = fx
        .store
        .read(|c| command_ops::last_fired(c, AUTO_KEY, &id, &task.moved_at))
        .unwrap();
    assert!(fired.is_some());
}

#[test]
fn a_card_without_a_pr_is_left_alone() {
    let fx = Fx::new();
    let id = "T-1";
    fx.card(id);
    block(&fx, id, REVIEW_ACTOR, TIMEOUT);
    assert!(
        fx.svc
            .retry_transient_blocks_at(after_block(&fx, id, 61))
            .is_empty()
    );
    assert_eq!(status(&fx, id), "blocked");
    assert!(retry_comments(&fx, id).is_empty());
}

/// `KANBAN_REVIEWER` of the `n`th spawned `kanbot review`.
fn reviewer_env(fx: &Fx, n: usize) -> String {
    let spec = fx
        .fake
        .specs()
        .into_iter()
        .filter(|s| s.program == "/opt/kanbot")
        .nth(n)
        .expect("a spawned review");
    spec.env
        .iter()
        .find(|(k, _)| k == "KANBAN_REVIEWER")
        .map(|(_, v)| v.to_string_lossy().into_owned())
        .expect("KANBAN_REVIEWER")
}

/// A review of `id` with `reviewer` (or the settings') that ends, then the timeout block.
fn timed_out_run(fx: &Fx, id: &str, reviewer: Option<Provider>) {
    fx.svc
        .submit_with_reviewer(id, "default", "a card", Mode::Button, false, reviewer)
        .unwrap();
    fx.svc.finish(id, Some(1), false);
    block(fx, id, REVIEW_ACTOR, TIMEOUT);
}

fn groq_settings(fx: &Fx) {
    fx.store
        .write(|tx| settings::set_text_settings(tx, &[("review_provider", Some("groq"))]))
        .unwrap();
}

#[test]
fn the_retry_keeps_the_reviewer_a_person_chose() {
    let fx = Fx::new();
    groq_settings(&fx);
    let id = fx.pr_card("testing");
    timed_out_run(&fx, &id, Some(Provider::Claude));
    assert_eq!(reviewer_env(&fx, 0), "claude");
    fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 5));
    assert_eq!(status(&fx, &id), "testing");
    assert_eq!(reviewer_env(&fx, 1), "claude", "not the settings' groq");
}

#[test]
fn the_retry_of_a_run_that_followed_the_settings_follows_them_again() {
    let fx = Fx::new();
    groq_settings(&fx);
    let id = fx.pr_card("testing");
    // An earlier run with a chosen reviewer must not leak into a later one.
    timed_out_run(&fx, &id, Some(Provider::Claude));
    fx.store
        .write(|tx| task_ops::move_to(tx, &id, "testing", REVIEW_ACTOR, None, None, None))
        .unwrap();
    timed_out_run(&fx, &id, None);
    fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 5));
    assert_eq!(status(&fx, &id), "testing");
    assert_eq!(reviewer_env(&fx, 2), "groq");
}
