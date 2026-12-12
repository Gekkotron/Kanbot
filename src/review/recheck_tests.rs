use super::*;
use crate::domain::actor::REVIEW_ACTOR;
use crate::ext::cmd::CmdOutput;
use crate::review::fixture::{Fx, PR};
use crate::store::history::{self, HistoryRow};
use crate::store::{StoreError, task_ops};

const TIMEOUT: &str = "review: claude timed out";
const VIEW: &str = "gh pr view https://github.com/bot/r/pull/7 --json state";

fn block(fx: &Fx, id: &str, actor: &str, comment: &str) {
    fx.store
        .write(|tx| task_ops::move_to(tx, id, "blocked", actor, Some(comment), None, None))
        .unwrap();
}

fn blocked_pr_card(fx: &Fx, actor: &str, comment: &str) -> String {
    let id = fx.pr_card("testing");
    block(fx, &id, actor, comment);
    id
}

fn pr_state(fx: &Fx, state: &str) {
    fx.fake
        .on("gh auth token --user bot", CmdOutput::ok("tok\n"));
    fx.fake
        .on(VIEW, CmdOutput::ok(format!(r#"{{"state":"{state}"}}"#)));
}

fn status(fx: &Fx, id: &str) -> String {
    fx.store
        .read(|c| tasks::get_required(c, &fx.svc.att_dir, id, Some(0)))
        .unwrap()
        .status
}

fn last_row(fx: &Fx, id: &str) -> HistoryRow {
    let rows = fx.store.read(|c| history::for_task(c, id, None)).unwrap();
    rows.last().unwrap().clone()
}

fn recheck(fx: &Fx) -> Vec<Rechecked> {
    fx.svc.recheck_blocked("default", "user").unwrap()
}

fn gh_views(fx: &Fx) -> usize {
    fx.fake
        .calls()
        .iter()
        .filter(|c| c.starts_with("gh pr view"))
        .count()
}

#[test]
fn a_card_whose_pr_is_merged_goes_to_done() {
    let fx = Fx::new();
    let id = blocked_pr_card(&fx, REVIEW_ACTOR, "review: merge refused: conflict");
    pr_state(&fx, "MERGED");
    let got = recheck(&fx);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id, id);
    assert_eq!(got[0].action, "done");
    assert_eq!(
        got[0].reason.as_deref(),
        Some("review: merge refused: conflict")
    );
    assert_eq!(status(&fx, &id), "done");
    let row = last_row(&fx, &id);
    assert_eq!(row.actor, "user");
    assert_eq!(row.from_status.as_deref(), Some("blocked"));
    assert_eq!(
        row.comment.unwrap(),
        format!("recheck: PR {PR} is already merged")
    );
}

#[test]
fn a_closed_pr_leaves_the_card_blocked() {
    let fx = Fx::new();
    let id = blocked_pr_card(&fx, REVIEW_ACTOR, TIMEOUT);
    pr_state(&fx, "CLOSED");
    let got = recheck(&fx);
    assert_eq!(got[0].action, "left");
    assert!(
        got[0].note.contains("closed without merging"),
        "{}",
        got[0].note
    );
    assert_eq!(status(&fx, &id), "blocked");
    assert!(fx.spawned().is_empty());
}

#[test]
fn a_transient_review_block_is_retried_now_without_waiting() {
    let fx = Fx::new();
    let id = blocked_pr_card(&fx, REVIEW_ACTOR, TIMEOUT);
    pr_state(&fx, "OPEN");
    let got = recheck(&fx);
    assert_eq!(got[0].action, "retried");
    assert_eq!(got[0].note, "review restarted (attempt 1 of 5)");
    assert_eq!(status(&fx, &id), "testing");
    assert_eq!(fx.spawned(), [format!("/opt/kanbot review {id} button")]);
    let row = last_row(&fx, &id);
    assert_eq!(row.actor, REVIEW_ACTOR);
    assert_eq!(
        row.comment.unwrap(),
        "review: retrying after a transient failure (claude timed out), attempt 1 of 5"
    );
}

#[test]
fn a_gh_failure_is_noted_and_the_transient_retry_still_runs() {
    let fx = Fx::new();
    let id = blocked_pr_card(&fx, REVIEW_ACTOR, TIMEOUT);
    fx.fake
        .on("gh auth token --user bot", CmdOutput::ok("tok\n"));
    fx.fake.on(VIEW, CmdOutput::fail(1, "HTTP 502"));
    let got = recheck(&fx);
    assert_eq!(got[0].action, "retried");
    assert!(
        got[0].note.contains("could not read the PR"),
        "{}",
        got[0].note
    );
    assert_eq!(status(&fx, &id), "testing");
}

#[test]
fn paused_automation_does_not_retry_but_still_finds_merged_prs() {
    let fx = Fx::new();
    fx.store
        .write(|tx| crate::store::settings::set_paused(tx, true))
        .unwrap();
    let open = blocked_pr_card(&fx, REVIEW_ACTOR, TIMEOUT);
    pr_state(&fx, "OPEN");
    let got = recheck(&fx);
    assert_eq!(got[0].action, "left");
    assert!(
        got[0].note.contains("automation is paused"),
        "{}",
        got[0].note
    );
    assert_eq!(status(&fx, &open), "blocked");
    assert!(fx.spawned().is_empty());

    let fx = Fx::new();
    fx.store
        .write(|tx| crate::store::settings::set_paused(tx, true))
        .unwrap();
    let merged = blocked_pr_card(&fx, REVIEW_ACTOR, TIMEOUT);
    pr_state(&fx, "MERGED");
    assert_eq!(recheck(&fx)[0].action, "done");
    assert_eq!(status(&fx, &merged), "done");
}

#[test]
fn spent_review_runs_and_spent_retries_say_what_to_do() {
    let fx = Fx::new();
    let runs = blocked_pr_card(
        &fx,
        "automation",
        "'review' already ran 3 times for this task (max_runs=3); not launching again. \
To allow new runs, a person or an interactive session must move the card out of Blocked, \
or a person must click Review & merge.",
    );
    let spent = blocked_pr_card(&fx, REVIEW_ACTOR, TIMEOUT);
    for n in 1..=5 {
        fx.store
            .write(|tx| {
                let c = format!(
                    "review: retrying after a transient failure (claude timed out), attempt {n} of 5"
                );
                task_ops::move_to(tx, &spent, "testing", REVIEW_ACTOR, Some(&c), None, None)
            })
            .unwrap();
        block(&fx, &spent, REVIEW_ACTOR, TIMEOUT);
    }
    pr_state(&fx, "OPEN");
    let got = recheck(&fx);
    let of = |id: &str| got.iter().find(|r| r.id == id).unwrap().clone();
    assert_eq!(of(&runs).action, "left");
    assert!(
        of(&runs).note.contains("Review & merge"),
        "{}",
        of(&runs).note
    );
    assert_eq!(of(&spent).action, "left");
    assert!(
        of(&spent).note.contains("automatic retries spent"),
        "{}",
        of(&spent).note
    );
    assert!(fx.spawned().is_empty());
}

#[test]
fn a_card_without_a_pr_is_left_without_calling_github() {
    let fx = Fx::new();
    fx.card("T-100");
    block(&fx, "T-100", "claude:T-100", "Blocked: not pushed yet");
    let got = recheck(&fx);
    assert_eq!(got[0].action, "left");
    assert_eq!(got[0].reason.as_deref(), Some("Blocked: not pushed yet"));
    assert!(got[0].note.contains("needs a person"), "{}", got[0].note);
    assert_eq!(gh_views(&fx), 0);
}

#[test]
fn only_the_blocked_unarchived_cards_of_the_project_are_checked() {
    let fx = Fx::new();
    fx.card("T-100");
    fx.card("T-101");
    block(&fx, "T-101", "user", "on hold");
    fx.store
        .write(|tx| task_ops::archive(tx, "T-101", true, "user", None))
        .unwrap();
    assert!(recheck(&fx).is_empty());
    let err = fx.svc.recheck_blocked("nope", "user").unwrap_err();
    assert!(matches!(err, StoreError::NotFound(_)), "{err:?}");
}

#[test]
fn without_a_github_user_the_note_says_so_once() {
    let fx = Fx::new();
    let svc = {
        let mut cfg = crate::review::ReviewConfig::for_tests(fx.dir.path());
        cfg.gh_user = None;
        ReviewService::new(
            fx.store.clone(),
            fx.fake.clone(),
            fx.hub.clone(),
            cfg,
            fx.dir.path().join("att"),
            crate::load::LoadGate::idle(),
            crate::usage_gates::UsageGates::off(),
        )
    };
    let id = blocked_pr_card(&fx, REVIEW_ACTOR, TIMEOUT);
    let got = svc.recheck_blocked("default", "user").unwrap();
    assert_eq!(got[0].action, "left");
    assert_eq!(
        got[0].note,
        "the review could not restart (no KANBAN_GH_USER)"
    );
    assert_eq!(status(&fx, &id), "blocked");
    assert_eq!(gh_views(&fx), 0);
}
