use std::sync::{Arc, Mutex};

use chrono::{Duration, Utc};

use super::*;
use crate::ext::cmd::CmdOutput;
use crate::review::fixture::{Fx, PR};
use crate::store::history;

const RED: &str = r#"[{"name":"build","state":"SUCCESS","bucket":"pass"},
{"name":"codecov/patch","state":"FAILURE","bucket":"fail"},
{"name":"lint","state":"CANCELLED","bucket":"cancel"}]"#;
const PASS: &str = r#"[{"name":"ci","state":"SUCCESS","bucket":"pass"}]"#;
const PENDING: &str = r#"[{"name":"ci","state":"PENDING","bucket":"pending"}]"#;

fn head(sha: &str) -> CmdOutput {
    CmdOutput::ok(format!(r#"{{"headRefOid":"{sha}"}}"#))
}

/// What GitHub answers; a test changes it between sweeps.
#[derive(Clone)]
struct Github {
    checks: Arc<Mutex<CmdOutput>>,
    head: Arc<Mutex<CmdOutput>>,
}

impl Github {
    fn checks(&self, out: CmdOutput) {
        *self.checks.lock().unwrap() = out;
    }

    fn head(&self, out: CmdOutput) {
        *self.head.lock().unwrap() = out;
    }
}

/// A Testing card of an Auto-merge project whose PR reads `checks` on GitHub at `sha`.
fn red_card(checks: &str, sha: &str) -> (Fx, String, Github) {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    fx.auto_merge(true);
    let gh = Github {
        checks: Arc::new(Mutex::new(CmdOutput::ok(checks))),
        head: Arc::new(Mutex::new(head(sha))),
    };
    fx.fake.on("gh auth token -u bot", CmdOutput::ok("tok\n"));
    let c = gh.checks.clone();
    fx.fake
        .on_fn("gh pr checks", move |_| c.lock().unwrap().clone());
    let h = gh.head.clone();
    fx.fake
        .on_fn("gh pr view", move |_| h.lock().unwrap().clone());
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
    assert!(
        !fx.fake
            .calls()
            .contains(&format!("gh pr view {PR} --json headRefOid"))
    );
}
