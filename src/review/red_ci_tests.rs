use chrono::{Duration, Utc};

use super::*;
use crate::domain::actor::REVIEW_ACTOR;
use crate::ext::cmd::CmdOutput;
use crate::review::fixture::{Fx, Github, head_json};
use crate::store::history;

const RED: &str = r#"[{"name":"build","state":"SUCCESS","bucket":"pass"},
{"name":"codecov/patch","state":"FAILURE","bucket":"fail"},
{"name":"lint","state":"CANCELLED","bucket":"cancel"}]"#;
const PASS: &str = r#"[{"name":"ci","state":"SUCCESS","bucket":"pass"}]"#;
const PENDING: &str = r#"[{"name":"ci","state":"PENDING","bucket":"pending"}]"#;

fn head(sha: &str) -> CmdOutput {
    head_json(sha, "MERGEABLE")
}

/// A Testing card of an Auto-merge project whose PR reads `checks` on GitHub at `sha`.
fn red_card(checks: &str, sha: &str) -> (Fx, String, Github) {
    let fx = Fx::new();
    let (id, gh) = fx.swept_card(checks, sha);
    (fx, id, gh)
}

fn later(secs: i64) -> chrono::DateTime<Utc> {
    Utc::now() + Duration::seconds(secs)
}

fn review_comments(fx: &Fx, id: &str) -> Vec<String> {
    fx.store
        .read(|c| history::for_task(c, id, None))
        .unwrap()
        .into_iter()
        .filter(|r| r.actor == REVIEW_ACTOR)
        .filter_map(|r| r.comment)
        .collect()
}

#[test]
fn the_comment_names_the_failing_checks() {
    let names = ["codecov/patch".to_string(), "lint".to_string()];
    assert_eq!(
        red_ci_comment(&names),
        "review: waiting, CI is failing: codecov/patch, lint (push a fix, or click Review & \
merge to let the review try one)"
    );
}

#[test]
fn a_pr_red_for_ten_minutes_gets_one_comment_per_head() {
    let (fx, id, _gh) = red_card(RED, "aaa");
    // First seen red: nothing yet.
    assert!(fx.svc.sweep_github_ci_at(None, Utc::now()).is_empty());
    assert!(review_comments(&fx, &id).is_empty());
    // Still red but not for long enough.
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS - 60));
    assert!(review_comments(&fx, &id).is_empty());
    // Ten minutes on the same head: one comment naming the failing checks.
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    assert_eq!(
        review_comments(&fx, &id),
        [red_ci_comment(&["codecov/patch".into(), "lint".into()])]
    );
    // Never twice for the same head, and no review was started.
    fx.svc.sweep_github_ci_at(None, later(3 * RED_WAIT_SECS));
    assert_eq!(review_comments(&fx, &id).len(), 1);
    assert!(fx.spawned().is_empty());
}

#[test]
fn a_new_push_starts_the_wait_again_and_gets_its_own_comment() {
    let (fx, id, gh) = red_card(RED, "aaa");
    fx.svc.sweep_github_ci_at(None, Utc::now());
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    assert_eq!(review_comments(&fx, &id).len(), 1);
    // A new head, still red: its own ten minutes, then its own comment.
    gh.head(head("bbb"));
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 10));
    assert_eq!(review_comments(&fx, &id).len(), 1);
    fx.svc
        .sweep_github_ci_at(None, later(2 * RED_WAIT_SECS + 20));
    assert_eq!(review_comments(&fx, &id).len(), 2);
}

#[test]
fn ci_going_green_starts_the_review_and_says_nothing() {
    let (fx, id, gh) = red_card(RED, "aaa");
    fx.svc.sweep_github_ci_at(None, Utc::now());
    gh.checks(CmdOutput::ok(PASS));
    assert_eq!(
        fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5)),
        std::slice::from_ref(&id)
    );
    assert!(review_comments(&fx, &id).is_empty());
    assert_eq!(fx.spawned(), [format!("/opt/kanbot review {id} auto")]);
}

#[test]
fn a_rerun_in_progress_restarts_the_wait() {
    let (fx, id, gh) = red_card(RED, "aaa");
    fx.svc.sweep_github_ci_at(None, Utc::now());
    // A re-run: pending again, then red again on the same head.
    gh.checks(CmdOutput::ok(PENDING));
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS / 2));
    gh.checks(CmdOutput::ok(RED));
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    assert!(review_comments(&fx, &id).is_empty());
    fx.svc
        .sweep_github_ci_at(None, later(2 * RED_WAIT_SECS + 10));
    assert_eq!(review_comments(&fx, &id).len(), 1);
}

#[test]
fn an_unreadable_head_or_ci_says_nothing() {
    // The head cannot be read.
    let (fx, id, gh) = red_card(RED, "aaa");
    gh.head(CmdOutput::fail(1, "HTTP 502"));
    fx.svc.sweep_github_ci_at(None, Utc::now());
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    assert!(review_comments(&fx, &id).is_empty());
    // The checks cannot be read: `none`, not `failure`.
    let (fx, id, gh) = red_card(RED, "aaa");
    gh.checks(CmdOutput::fail(1, "HTTP 502"));
    fx.svc.sweep_github_ci_at(None, Utc::now());
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    assert!(review_comments(&fx, &id).is_empty());
    assert!(!fx.fake.calls().iter().any(|c| c.starts_with("gh pr view")));
}

#[test]
fn only_auto_merge_projects_unpaused_and_idle_cards_are_watched() {
    // Not an Auto-merge project.
    let (fx, id, _gh) = red_card(RED, "aaa");
    fx.auto_merge(false);
    fx.svc.sweep_github_ci_at(None, Utc::now());
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    assert!(review_comments(&fx, &id).is_empty());
    // Automation paused.
    let (fx, id, _gh) = red_card(RED, "aaa");
    fx.set(&[("automation_paused", 1)]);
    fx.svc.sweep_github_ci_at(None, Utc::now());
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    assert!(review_comments(&fx, &id).is_empty());
    // A review is already queued or running: it handles CI itself.
    let (fx, id, _gh) = red_card(RED, "aaa");
    fx.submit(&id);
    fx.svc.sweep_github_ci_at(None, Utc::now());
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    assert!(review_comments(&fx, &id).is_empty());
    assert!(!fx.fake.calls().iter().any(|c| c.starts_with("gh pr view")));
}

/// `gh pr view` answering head `sha` on base `main`.
fn head_on_main(sha: &str) -> CmdOutput {
    CmdOutput::ok(format!(
        r#"{{"headRefOid":"{sha}","mergeable":"MERGEABLE","baseRefName":"main"}}"#
    ))
}

/// GitHub's `main` of the PR's repository, which a test moves.
fn main_at(fx: &Fx, sha: &str) -> std::sync::Arc<std::sync::Mutex<String>> {
    let main = std::sync::Arc::new(std::sync::Mutex::new(sha.to_string()));
    let m = main.clone();
    fx.fake
        .on_fn("gh api repos/bot/r/git/ref/heads/main", move |_| {
            CmdOutput::ok(format!(r#"{{"object":{{"sha":"{}"}}}}"#, m.lock().unwrap()))
        });
    main
}

fn updates(fx: &Fx) -> usize {
    fx.fake
        .calls()
        .iter()
        .filter(|c| c.starts_with("gh pr update-branch"))
        .count()
}

#[test]
fn a_red_pr_is_updated_once_each_time_its_base_moves() {
    let (fx, id, gh) = red_card(RED, "aaa");
    gh.head(head_on_main("aaa"));
    let main = main_at(&fx, "b1");
    fx.fake
        .on("gh pr update-branch", CmdOutput::ok("updated\n"));
    fx.svc.sweep_github_ci_at(None, Utc::now());
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    // The base it waits on: nothing to do yet.
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 65));
    assert_eq!(updates(&fx), 0);
    *main.lock().unwrap() = "b2c3d4e5f6".into();
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 125));
    assert_eq!(updates(&fx), 1);
    assert!(fx.fake.calls().contains(&format!(
        "gh pr update-branch {}",
        crate::review::fixture::PR
    )));
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 185));
    assert_eq!(updates(&fx), 1, "once per base commit");
    let said = review_comments(&fx, &id);
    assert_eq!(said.len(), 2);
    assert_eq!(
        said[1],
        "review: CI is failing and main moved to b2c3d4e: merged it into the PR branch, so CI \
runs again on the new base"
    );
    assert!(fx.spawned().is_empty());
}

#[test]
fn a_failed_update_says_why_once_for_that_base() {
    let (fx, id, gh) = red_card(RED, "aaa");
    gh.head(head_on_main("aaa"));
    let main = main_at(&fx, "b1");
    fx.fake.on(
        "gh pr update-branch",
        CmdOutput::fail(1, "merge conflict between base and head"),
    );
    fx.svc.sweep_github_ci_at(None, Utc::now());
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    *main.lock().unwrap() = "b2c3d4e5f6".into();
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 65));
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 125));
    assert_eq!(updates(&fx), 1);
    let said = review_comments(&fx, &id);
    assert_eq!(said.len(), 2);
    assert!(
        said[1].starts_with(
            "review: CI is failing and main moved to b2c3d4e, but the PR branch could not be \
updated: gh pr update-branch failed: merge conflict"
        ),
        "{}",
        said[1]
    );
}

#[test]
fn a_base_seen_before_a_new_ci_run_does_not_count_as_a_move() {
    let (fx, _id, gh) = red_card(RED, "aaa");
    gh.head(head_on_main("aaa"));
    let main = main_at(&fx, "b1");
    fx.fake
        .on("gh pr update-branch", CmdOutput::ok("updated\n"));
    fx.svc.sweep_github_ci_at(None, Utc::now());
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    // A push runs CI again (pending), then reads red again, while main moved.
    gh.checks(CmdOutput::ok(PENDING));
    gh.head(head_on_main("bbb"));
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 65));
    *main.lock().unwrap() = "b2".into();
    gh.checks(CmdOutput::ok(RED));
    gh.head(head_on_main("ccc"));
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 125));
    fx.svc
        .sweep_github_ci_at(None, later(2 * RED_WAIT_SECS + 200));
    assert_eq!(updates(&fx), 0);
}

fn red_bases(fx: &Fx, id: &str) -> Vec<String> {
    fx.store
        .read(|c| command_ops::firings(c, RED_BASE_KEY, Some(id)))
        .unwrap()
        .into_iter()
        .map(|(_, anchor, _)| anchor)
        .collect()
}

#[test]
fn a_green_read_drops_the_bases_seen_on_red_even_when_it_starts_the_review() {
    let (fx, id, gh) = red_card(RED, "aaa");
    gh.head(head_on_main("aaa"));
    main_at(&fx, "b1");
    fx.svc.sweep_github_ci_at(None, Utc::now());
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    assert_eq!(red_bases(&fx, &id), ["b1"]);
    // Green: the review starts, and the next red wait compares with the base it sees then.
    gh.checks(CmdOutput::ok(PASS));
    assert_eq!(
        fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 65)),
        std::slice::from_ref(&id)
    );
    assert!(red_bases(&fx, &id).is_empty());
}

#[test]
fn an_unread_ci_keeps_the_bases_seen_on_red() {
    let (fx, id, gh) = red_card(RED, "aaa");
    gh.head(head_on_main("aaa"));
    main_at(&fx, "b1");
    fx.svc.sweep_github_ci_at(None, Utc::now());
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    gh.checks(CmdOutput::fail(1, "HTTP 502"));
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 65));
    assert_eq!(red_bases(&fx, &id), ["b1"]);
    gh.checks(CmdOutput::ok(PENDING));
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 125));
    assert!(red_bases(&fx, &id).is_empty());
}

#[test]
fn a_pr_whose_base_is_unknown_reads_no_branch() {
    let (fx, _id, _gh) = red_card(RED, "aaa");
    fx.svc.sweep_github_ci_at(None, Utc::now());
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    assert!(!fx.fake.calls().iter().any(|c| c.starts_with("gh api")));
}

/// Backdate the card's red-base rows, as if recorded `secs` before its current stay began.
fn backdate_red_bases(fx: &Fx, id: &str, secs: i64) {
    let moved = crate::domain::time::parse_iso(&fx.task(id).moved_at).unwrap();
    let at = crate::domain::time::format_iso(moved - Duration::seconds(secs));
    fx.store
        .write(|tx| {
            tx.execute(
                "UPDATE rule_firings SET fired_at=?1 WHERE rule_key=?2 AND task_id=?3",
                rusqlite::params![at, RED_BASE_KEY, id],
            )?;
            Ok(())
        })
        .unwrap();
}

fn move_card(fx: &Fx, id: &str, to: &str) {
    fx.store
        .write(|tx| crate::store::task_ops::move_to(tx, id, to, "someone", None, None, None))
        .unwrap();
}

#[test]
fn a_card_back_in_testing_still_red_only_records_the_base_it_sees() {
    let (fx, id, gh) = red_card(RED, "aaa");
    gh.head(head_on_main("aaa"));
    let main = main_at(&fx, "b1");
    fx.fake
        .on("gh pr update-branch", CmdOutput::ok("updated\n"));
    fx.svc.sweep_github_ci_at(None, Utc::now());
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    assert_eq!(red_bases(&fx, &id), ["b1"]);
    // It leaves Testing and comes back before a sweep runs, still red; main moved meanwhile.
    move_card(&fx, &id, "in_progress");
    move_card(&fx, &id, "testing");
    backdate_red_bases(&fx, &id, 3600);
    *main.lock().unwrap() = "b2".into();
    fx.svc
        .sweep_github_ci_at(None, later(2 * RED_WAIT_SECS + 5));
    fx.svc
        .sweep_github_ci_at(None, later(3 * RED_WAIT_SECS + 10));
    assert_eq!(updates(&fx), 0, "the base of an earlier stay is no move");
    assert_eq!(red_bases(&fx, &id), ["b2"]);
}

#[test]
fn the_sweep_prunes_the_red_bases_of_cards_out_of_testing() {
    let (fx, id, gh) = red_card(RED, "aaa");
    gh.head(head_on_main("aaa"));
    main_at(&fx, "b1");
    fx.svc.sweep_github_ci_at(None, Utc::now());
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    let other = fx.pr_card("testing");
    fx.store
        .write(|tx| command_ops::record_firing(tx, RED_BASE_KEY, &other, "b1"))
        .unwrap();
    // One card is done, the other archived: the next sweep drops both rows.
    move_card(&fx, &id, "done");
    fx.store
        .write(|tx| crate::store::task_ops::archive(tx, &other, true, "someone", None))
        .unwrap();
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 65));
    assert!(red_bases(&fx, &id).is_empty());
    assert!(red_bases(&fx, &other).is_empty());
}

#[test]
fn a_card_still_in_testing_keeps_its_red_bases_through_the_prune() {
    let (fx, id, gh) = red_card(RED, "aaa");
    gh.head(head_on_main("aaa"));
    main_at(&fx, "b1");
    fx.svc.sweep_github_ci_at(None, Utc::now());
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 5));
    fx.svc.sweep_github_ci_at(None, later(RED_WAIT_SECS + 65));
    assert_eq!(red_bases(&fx, &id), ["b1"]);
}
