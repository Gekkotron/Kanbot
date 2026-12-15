//! The sync's PR lookup on a repository the board's GitHub account cannot see (T-456).

use super::*;
use crate::autopilot::sync_fixture::*;
use crate::ext::cmd::CmdOutput;

const DENIED: &str = "GraphQL: Could not resolve to a Repository with the name 'o/r'. (repository)";
const LONG_AGO: &str = "2000-01-01T00:00:00+00:00";

fn lookups(s: &Setup) -> usize {
    s.f.fake
        .calls()
        .iter()
        .filter(|c| c.starts_with("gh pr "))
        .count()
}

fn sync_comments(s: &Setup) -> Vec<String> {
    s.f.comments(&s.card)
        .into_iter()
        .filter(|(actor, _)| actor == SYNC_ACTOR)
        .map(|(_, text)| text)
        .collect()
}

fn set_memo(s: &Setup, change: impl FnOnce(&mut SyncMemo)) {
    checkpoint(&s.f.ctx, &s.card, change).unwrap();
}

fn denied_setup() -> Setup {
    let s = setup();
    agent_rules(&s, "working", "implementing");
    s.f.fake.on("gh auth token", CmdOutput::ok("tok"));
    s
}

#[test]
fn a_repo_the_account_cannot_see_is_looked_up_hourly_with_one_comment() {
    let s = denied_setup();
    s.f.fake.on("gh pr list", CmdOutput::fail(1, DENIED));
    assert_eq!(run_sync(&s.f.ctx), "synced 1 card(s)");
    assert_eq!(lookups(&s), 1);
    let first = memo(&s).unwrap().pr_denied.expect("denial remembered");
    let comments = sync_comments(&s);
    assert_eq!(comments.len(), 1, "{comments:?}");
    assert!(
        comments[0].starts_with("⚠ The board's GitHub account (bot) cannot see"),
        "{}",
        comments[0]
    );
    assert!(comments[0].contains("Could not resolve to a Repository"));

    // within the hour: no gh call, no new comment
    run_sync(&s.f.ctx);
    assert_eq!(lookups(&s), 1);
    assert_eq!(memo(&s).unwrap().pr_denied.as_deref(), Some(first.as_str()));
    assert_eq!(sync_comments(&s).len(), 1);

    // an hour later: one more try, still denied, still one comment
    set_memo(&s, |m| m.pr_denied = Some(LONG_AGO.into()));
    run_sync(&s.f.ctx);
    assert_eq!(lookups(&s), 2);
    assert_ne!(memo(&s).unwrap().pr_denied.as_deref(), Some(LONG_AGO));
    assert_eq!(sync_comments(&s).len(), 1);
}

#[test]
fn during_the_backoff_the_last_known_pr_and_ci_stay() {
    let s = denied_setup();
    s.f.fake.on("gh pr ", CmdOutput::fail(1, DENIED));
    set_memo(&s, |m| {
        m.pr_url = Some(PR.into());
        m.pr_number = Some(7);
        m.ci = Some("success".into());
        m.pr_denied = Some(crate::domain::time::now_iso());
    });
    run_sync(&s.f.ctx);
    assert_eq!(lookups(&s), 0);
    let st = status(&s).unwrap();
    assert_eq!(
        (st.pr_url.as_deref(), st.pr_number, st.ci.as_deref()),
        (Some(PR), Some(7), Some("success"))
    );
}

#[test]
fn a_lookup_that_works_again_ends_the_denial() {
    let s = denied_setup();
    set_memo(&s, |m| m.pr_denied = Some(LONG_AGO.into()));
    s.f.fake.on(
        "gh pr list --head feat/x",
        CmdOutput::ok(format!(r#"[{{"url":"{PR}"}}]"#)),
    );
    s.f.fake.on(
        &format!("gh pr view {PR}"),
        CmdOutput::ok(r#"{"number":7,"statusCheckRollup":[]}"#),
    );
    run_sync(&s.f.ctx);
    let m = memo(&s).unwrap();
    assert_eq!((m.pr_denied, m.pr_number), (None, Some(7)));
    assert!(sync_comments(&s).is_empty());
}

#[test]
fn a_transient_gh_error_is_retried_next_pass_without_a_comment() {
    let s = denied_setup();
    s.f.fake.on(
        "gh pr list",
        CmdOutput::fail(1, "error connecting to api.github.com"),
    );
    run_sync(&s.f.ctx);
    run_sync(&s.f.ctx);
    assert_eq!(lookups(&s), 2);
    assert_eq!(memo(&s).unwrap().pr_denied, None);
    assert!(sync_comments(&s).is_empty());
}

#[test]
fn a_project_account_denial_points_at_the_project_setting() {
    let s = denied_setup();
    s.f.ctx
        .store
        .write(|tx| {
            let patch = crate::store::projects::ProjectPatch {
                gh_user: Some("alt".into()),
                ..Default::default()
            };
            crate::store::projects::update(tx, "demo", &patch)
        })
        .unwrap();
    s.f.fake.on("gh pr list", CmdOutput::fail(1, DENIED));
    run_sync(&s.f.ctx);
    let comments = sync_comments(&s);
    assert_eq!(comments.len(), 1, "{comments:?}");
    assert!(
        comments[0].starts_with("⚠ This project's GitHub account (alt) cannot see"),
        "{}",
        comments[0]
    );
    assert!(!comments[0].contains("KANBAN_GH_USER"), "{}", comments[0]);
}
