use chrono::{Duration, Utc};

use super::*;
use crate::domain::actor::REVIEW_ACTOR;
use crate::ext::cmd::CmdOutput;
use crate::review::fixture::{Fx, head_json};
use crate::review::red_ci::RED_WAIT_SECS;
use crate::store::history;

const NO_CHECKS: &str = "[]";
const FAIL: &str = r#"[{"name":"ci","state":"FAILURE","bucket":"fail"}]"#;
const PASS: &str = r#"[{"name":"ci","state":"SUCCESS","bucket":"pass"}]"#;
const PENDING: &str = r#"[{"name":"build","state":"SUCCESS","bucket":"pass"},
{"name":"e2e","state":"PENDING","bucket":"pending"},
{"name":"lint","state":"QUEUED","bucket":"pending"}]"#;

fn later(secs: i64) -> chrono::DateTime<Utc> {
    Utc::now() + Duration::seconds(secs)
}

fn sweep(fx: &Fx, secs: i64) -> Vec<String> {
    fx.svc.sweep_github_ci_at(None, later(secs))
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

fn auto_review(id: &str) -> Vec<String> {
    vec![format!("/opt/kanbot review {id} auto")]
}

#[test]
fn a_pr_with_no_checks_is_auto_reviewed_after_ten_minutes() {
    let fx = Fx::new();
    let (id, _gh) = fx.swept_card(NO_CHECKS, "aaa");
    assert!(sweep(&fx, 0).is_empty(), "first seen without checks");
    assert!(sweep(&fx, NONE_WAIT_SECS - 60).is_empty());
    assert!(fx.spawned().is_empty());
    assert_eq!(sweep(&fx, NONE_WAIT_SECS + 5), std::slice::from_ref(&id));
    assert_eq!(fx.spawned(), auto_review(&id));
    // Once per stay in Testing, and nothing said: the review speaks for itself.
    assert!(sweep(&fx, 3 * NONE_WAIT_SECS).is_empty());
    assert_eq!(fx.spawned().len(), 1);
    assert!(review_comments(&fx, &id).is_empty());
}

#[test]
fn checks_slow_to_register_are_not_reviewed_early() {
    let fx = Fx::new();
    let (id, gh) = fx.swept_card(NO_CHECKS, "aaa");
    sweep(&fx, 0);
    // The checks show up after a few minutes: CI runs, no review yet.
    gh.checks(CmdOutput::ok(PENDING));
    assert!(sweep(&fx, 300).is_empty());
    assert!(sweep(&fx, NONE_WAIT_SECS + 5).is_empty());
    // No checks again on the same head: the wait starts over.
    gh.checks(CmdOutput::ok(NO_CHECKS));
    assert!(sweep(&fx, NONE_WAIT_SECS + 10).is_empty());
    assert!(fx.spawned().is_empty());
    // Green: reviewed as usual.
    gh.checks(CmdOutput::ok(PASS));
    assert_eq!(sweep(&fx, NONE_WAIT_SECS + 20), std::slice::from_ref(&id));
}

#[test]
fn a_push_starts_the_no_checks_wait_again() {
    let fx = Fx::new();
    let (id, gh) = fx.swept_card(NO_CHECKS, "aaa");
    sweep(&fx, 0);
    gh.head(head_json("bbb", "MERGEABLE"));
    assert!(sweep(&fx, NONE_WAIT_SECS + 5).is_empty());
    assert_eq!(
        sweep(&fx, 2 * NONE_WAIT_SECS + 10),
        std::slice::from_ref(&id)
    );
}

#[test]
fn a_conflicting_pr_is_auto_reviewed_at_once() {
    // GitHub runs no checks on a conflicting PR: the run merges the base first (A.2.3).
    for checks in [NO_CHECKS, FAIL, PENDING] {
        let fx = Fx::new();
        let (id, gh) = fx.swept_card(checks, "aaa");
        gh.head(head_json("aaa", "CONFLICTING"));
        assert_eq!(sweep(&fx, 0), std::slice::from_ref(&id), "{checks}");
        assert_eq!(fx.spawned(), auto_review(&id));
        assert!(review_comments(&fx, &id).is_empty());
    }
}

#[test]
fn ci_pending_for_thirty_minutes_gets_one_comment_per_head() {
    let fx = Fx::new();
    let (id, gh) = fx.swept_card(PENDING, "aaa");
    sweep(&fx, 0);
    sweep(&fx, PENDING_WAIT_SECS - 60);
    assert!(review_comments(&fx, &id).is_empty());
    sweep(&fx, PENDING_WAIT_SECS + 5);
    let said = pending_ci_comment(&["e2e".into(), "lint".into()]);
    assert_eq!(review_comments(&fx, &id), std::slice::from_ref(&said));
    assert_eq!(
        said,
        "review: waiting, CI still pending after 30 min: e2e, lint (re-run it on GitHub, or \
click Review & merge)"
    );
    sweep(&fx, 3 * PENDING_WAIT_SECS);
    assert_eq!(review_comments(&fx, &id).len(), 1);
    // A push: its own wait, then its own comment.
    gh.head(head_json("bbb", "MERGEABLE"));
    sweep(&fx, 3 * PENDING_WAIT_SECS + 10);
    assert_eq!(review_comments(&fx, &id).len(), 1);
    sweep(&fx, 4 * PENDING_WAIT_SECS + 20);
    assert_eq!(review_comments(&fx, &id).len(), 2);
    assert!(fx.spawned().is_empty());
}

#[test]
fn each_state_starts_its_own_wait() {
    // Red for a while, then no checks: the no-checks wait starts from zero.
    let fx = Fx::new();
    let (id, gh) = fx.swept_card(FAIL, "aaa");
    sweep(&fx, 0);
    gh.checks(CmdOutput::ok(NO_CHECKS));
    assert!(sweep(&fx, RED_WAIT_SECS + 5).is_empty());
    assert_eq!(
        sweep(&fx, RED_WAIT_SECS + NONE_WAIT_SECS + 10),
        std::slice::from_ref(&id)
    );
    assert!(review_comments(&fx, &id).is_empty());
}

#[test]
fn an_unreadable_pr_does_nothing() {
    // The checks cannot be read: not "no checks", and the PR is not read either.
    let fx = Fx::new();
    let (id, gh) = fx.swept_card(NO_CHECKS, "aaa");
    gh.checks(CmdOutput::fail(1, "HTTP 502"));
    sweep(&fx, 0);
    assert!(sweep(&fx, NONE_WAIT_SECS + 5).is_empty());
    assert!(!fx.fake.calls().iter().any(|c| c.starts_with("gh pr view")));
    // The head cannot be read.
    gh.checks(CmdOutput::ok(NO_CHECKS));
    gh.head(CmdOutput::fail(1, "HTTP 502"));
    sweep(&fx, 0);
    assert!(sweep(&fx, NONE_WAIT_SECS + 5).is_empty());
    assert!(fx.spawned().is_empty());
    assert!(review_comments(&fx, &id).is_empty());
}

#[test]
fn only_auto_merge_projects_unpaused_are_reviewed_without_checks() {
    let fx = Fx::new();
    let (_id, _gh) = fx.swept_card(NO_CHECKS, "aaa");
    fx.auto_merge(false);
    sweep(&fx, 0);
    assert!(sweep(&fx, NONE_WAIT_SECS + 5).is_empty());
    let fx = Fx::new();
    let (_id, _gh) = fx.swept_card(NO_CHECKS, "aaa");
    fx.set(&[("automation_paused", 1)]);
    sweep(&fx, 0);
    assert!(sweep(&fx, NONE_WAIT_SECS + 5).is_empty());
    assert!(fx.spawned().is_empty());
}
