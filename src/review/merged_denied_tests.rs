//! The merged-PR sweep and a repository the board's GitHub account cannot see: it shares the
//! sync's hourly retry (memo `pr_denied`, docs/BEHAVIOR.md A.1.3 step 5).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::domain::actor::REVIEW_ACTOR;
use crate::ext::cmd::CmdOutput;
use crate::review::fixture::Fx;
use crate::store::history::{self, HistoryRow};
use crate::store::tasks;
use crate::store::worker_sync::{self, SyncMemo};

const VIEW: &str = "gh pr view https://github.com/bot/r/pull/7 --json state";
const DENIED: &str = "GraphQL: Could not resolve to a Repository with the name 'bot/r'. \
                      (repository)";
const T0: &str = "2026-12-10T10:00:00+00:00";

fn gh_ok(fx: &Fx) {
    fx.fake
        .on("gh auth token --user bot", CmdOutput::ok("tok\n"));
}

/// `10:mm` (or `11:00` for 60) on the day of [`T0`].
fn at(minutes: u32) -> String {
    format!(
        "2026-12-10T{:02}:{:02}:00+00:00",
        10 + minutes / 60,
        minutes % 60
    )
}

fn views(fx: &Fx) -> usize {
    fx.fake.calls().iter().filter(|c| *c == VIEW).count()
}

fn memo(fx: &Fx, id: &str) -> Option<SyncMemo> {
    fx.store.read(|c| worker_sync::get(c, id)).unwrap()
}

fn denied_at(fx: &Fx, id: &str) -> Option<String> {
    memo(fx, id).and_then(|m| m.pr_denied)
}

fn status(fx: &Fx, id: &str) -> String {
    fx.store
        .read(|c| tasks::get_required(c, &fx.svc.att_dir, id, Some(0)))
        .unwrap()
        .status
}

fn denial_comments(fx: &Fx, id: &str) -> Vec<HistoryRow> {
    fx.store
        .read(|c| history::for_task(c, id, None))
        .unwrap()
        .into_iter()
        .filter(|r| {
            r.action == "comment"
                && r.comment
                    .as_deref()
                    .is_some_and(|t| t.contains("cannot see this card's repository"))
        })
        .collect()
}

/// gh cannot resolve the PR's repository until `visible` is set; then the PR is `state`.
fn repo_hidden_until(fx: &Fx, visible: &Arc<AtomicBool>, state: &'static str) {
    let v = visible.clone();
    fx.fake.on_fn(VIEW, move |_| {
        if v.load(Ordering::SeqCst) {
            CmdOutput::ok(format!(r#"{{"state":"{state}"}}"#))
        } else {
            CmdOutput::fail(1, DENIED)
        }
    });
}

#[test]
fn an_unresolvable_repo_is_read_once_an_hour_across_sweeps() {
    let fx = Fx::new();
    gh_ok(&fx);
    let id = fx.pr_card("testing");
    let visible = Arc::new(AtomicBool::new(false));
    repo_hidden_until(&fx, &visible, "OPEN");

    assert!(fx.svc.sweep_merged_prs_at(T0).is_empty());
    assert_eq!(views(&fx), 1);
    assert_eq!(denied_at(&fx, &id).as_deref(), Some(T0));
    let said = denial_comments(&fx, &id);
    assert_eq!(said.len(), 1, "one comment for the episode");
    assert_eq!(said[0].actor, REVIEW_ACTOR);

    for m in 1..60 {
        assert!(fx.svc.sweep_merged_prs_at(&at(m)).is_empty());
    }
    assert_eq!(views(&fx), 1, "no gh call within the hour");

    assert!(fx.svc.sweep_merged_prs_at(&at(60)).is_empty());
    assert_eq!(views(&fx), 2, "tried again after an hour");
    assert_eq!(denied_at(&fx, &id), Some(at(60)), "the hour restarts");
    assert_eq!(denial_comments(&fx, &id).len(), 1, "no second comment");
    assert_eq!(status(&fx, &id), "testing");
}

#[test]
fn once_visible_the_pr_is_picked_up_on_the_next_allowed_check() {
    let fx = Fx::new();
    gh_ok(&fx);
    let id = fx.pr_card("testing");
    let visible = Arc::new(AtomicBool::new(false));
    repo_hidden_until(&fx, &visible, "MERGED");

    assert!(fx.svc.sweep_merged_prs_at(T0).is_empty());
    visible.store(true, Ordering::SeqCst);
    assert!(fx.svc.sweep_merged_prs_at(&at(30)).is_empty());
    assert_eq!(views(&fx), 1);

    assert_eq!(fx.svc.sweep_merged_prs_at(&at(60)), vec![id.clone()]);
    assert_eq!(status(&fx, &id), "done");
    assert_eq!(views(&fx), 2);
}

#[test]
fn a_lookup_that_works_clears_the_denial_for_the_sync_too() {
    let fx = Fx::new();
    gh_ok(&fx);
    let id = fx.pr_card("testing");
    let visible = Arc::new(AtomicBool::new(false));
    repo_hidden_until(&fx, &visible, "OPEN");

    fx.svc.sweep_merged_prs_at(T0);
    visible.store(true, Ordering::SeqCst);
    fx.svc.sweep_merged_prs_at(&at(60));
    assert_eq!(denied_at(&fx, &id), None);
    // Read every sweep again.
    fx.svc.sweep_merged_prs_at(&at(61));
    assert_eq!(views(&fx), 3);
}

#[test]
fn a_transient_error_is_retried_on_the_next_sweep() {
    let fx = Fx::new();
    gh_ok(&fx);
    let id = fx.pr_card("testing");
    fx.fake
        .on(VIEW, CmdOutput::fail(1, "HTTP 502: Bad Gateway"));
    for m in 0..3 {
        assert!(fx.svc.sweep_merged_prs_at(&at(m)).is_empty());
    }
    assert_eq!(views(&fx), 3);
    assert_eq!(denied_at(&fx, &id), None);
    assert!(denial_comments(&fx, &id).is_empty());
}

#[test]
fn a_denial_the_sync_recorded_spaces_the_sweep_and_is_not_commented_again() {
    let fx = Fx::new();
    gh_ok(&fx);
    let id = fx.pr_card("testing");
    fx.fake.on(VIEW, CmdOutput::fail(1, DENIED));
    let mut m = SyncMemo {
        task_id: id.clone(),
        pr_number: Some(7),
        ..Default::default()
    };
    m.pr_denied = Some(T0.into());
    fx.store.write(|tx| worker_sync::put(tx, &m)).unwrap();

    fx.svc.sweep_merged_prs_at(&at(59));
    assert_eq!(views(&fx), 0);

    fx.svc.sweep_merged_prs_at(&at(60));
    assert_eq!(views(&fx), 1);
    let after = memo(&fx, &id).unwrap();
    assert_eq!(after.pr_denied, Some(at(60)));
    assert_eq!(after.pr_number, Some(7), "the rest of the memo is kept");
    assert!(denial_comments(&fx, &id).is_empty());
}
