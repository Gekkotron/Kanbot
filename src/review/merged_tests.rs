use crate::domain::actor::REVIEW_ACTOR;
use crate::ext::cmd::CmdOutput;
use crate::review::Mode;
use crate::review::fixture::{Fx, PR};
use crate::store::history::{self, HistoryRow};
use crate::store::projects::{self, ProjectPatch};
use crate::store::task_ops::{self, NewTask};
use crate::store::{settings as store_settings, tasks};

const VIEW: &str = "gh pr view https://github.com/bot/r/pull/7 --json state";
const OTHER: &str = "https://github.com/bot/site/pull/3";
const OTHER_VIEW: &str = "gh pr view https://github.com/bot/site/pull/3 --json state";

fn gh_ok(fx: &Fx) {
    fx.fake
        .on("gh auth token --user bot", CmdOutput::ok("tok\n"));
}

fn state(s: &str) -> CmdOutput {
    CmdOutput::ok(format!(r#"{{"state":"{s}"}}"#))
}

fn status(fx: &Fx, id: &str) -> String {
    fx.store
        .read(|c| tasks::get_required(c, &fx.svc.att_dir, id, Some(0)))
        .unwrap()
        .status
}

fn rows(fx: &Fx, id: &str) -> Vec<HistoryRow> {
    fx.store.read(|c| history::for_task(c, id, None)).unwrap()
}

fn views(fx: &Fx, line: &str) -> usize {
    fx.fake.calls().iter().filter(|c| *c == line).count()
}

/// A card in `status` carrying these PR links.
fn card_with(fx: &Fx, status: &str, prs: &[&str]) -> String {
    fx.store
        .write(|tx| {
            let mut n = NewTask::new("a card", "default");
            n.status = status.into();
            n.links = prs
                .iter()
                .map(|u| serde_json::json!({"type": "pr", "value": u}))
                .collect();
            task_ops::create(tx, &n, "tester")
        })
        .unwrap()
}

/// The project's checkout is at `/repo`, whose origin is `owner/repo` on GitHub.
fn project_origin(fx: &Fx, repo: &str) {
    fx.store
        .write(|tx| {
            let p = ProjectPatch {
                path: Some("/repo".into()),
                ..ProjectPatch::default()
            };
            projects::update(tx, "default", &p).map(|_| ())
        })
        .unwrap();
    fx.fake.on(
        "git -C /repo remote get-url origin",
        CmdOutput::ok(format!("git@github.com:{repo}.git\n")),
    );
}

#[test]
fn a_pr_merged_between_sweeps_moves_the_testing_card_to_done_once() {
    let fx = Fx::new();
    gh_ok(&fx);
    let id = fx.pr_card("testing");
    fx.fake.once(VIEW, state("OPEN"));
    fx.fake.on(VIEW, state("MERGED"));

    assert!(fx.svc.sweep_merged_prs().is_empty());
    assert_eq!(status(&fx, &id), "testing");

    assert_eq!(fx.svc.sweep_merged_prs(), vec![id.clone()]);
    assert_eq!(status(&fx, &id), "done");
    let last = rows(&fx, &id).last().unwrap().clone();
    assert_eq!(last.action, "move");
    assert_eq!(last.actor, REVIEW_ACTOR);
    assert_eq!(last.from_status.as_deref(), Some("testing"));
    assert_eq!(
        last.comment.as_deref(),
        Some("✅ PR #7 was merged on GitHub")
    );

    // Done now: the next sweep does not read it again nor move it twice.
    assert!(fx.svc.sweep_merged_prs().is_empty());
    assert_eq!(views(&fx, VIEW), 2);
    let moves = rows(&fx, &id)
        .iter()
        .filter(|r| r.to_status.as_deref() == Some("done"))
        .count();
    assert_eq!(moves, 1);
}

#[test]
fn a_uat_card_with_a_merged_pr_goes_to_done() {
    let fx = Fx::new();
    gh_ok(&fx);
    let id = fx.pr_card("uat");
    fx.fake.on(VIEW, state("MERGED"));
    assert_eq!(fx.svc.sweep_merged_prs(), vec![id.clone()]);
    assert_eq!(status(&fx, &id), "done");
    let last = rows(&fx, &id).last().unwrap().clone();
    assert_eq!(last.from_status.as_deref(), Some("uat"));
}

#[test]
fn cards_in_other_columns_are_never_read() {
    let fx = Fx::new();
    gh_ok(&fx);
    fx.fake.on(VIEW, state("MERGED"));
    let ids: Vec<String> = ["analyst", "in_progress", "blocked", "approved"]
        .iter()
        .map(|s| fx.pr_card(s))
        .collect();
    assert!(fx.svc.sweep_merged_prs().is_empty());
    assert_eq!(views(&fx, VIEW), 0);
    for (id, s) in ids
        .iter()
        .zip(["analyst", "in_progress", "blocked", "approved"])
    {
        assert_eq!(status(&fx, id), s);
    }
}

#[test]
fn an_open_or_closed_pr_or_a_gh_error_leaves_the_card() {
    let fx = Fx::new();
    gh_ok(&fx);
    let id = fx.pr_card("testing");
    fx.fake.once(VIEW, state("OPEN"));
    fx.fake.once(VIEW, state("CLOSED"));
    fx.fake.once(VIEW, CmdOutput::fail(1, "HTTP 502"));
    for _ in 0..3 {
        assert!(fx.svc.sweep_merged_prs().is_empty());
    }
    assert_eq!(status(&fx, &id), "testing");
    assert_eq!(views(&fx, VIEW), 3);
}

#[test]
fn archived_cards_and_cards_without_a_pr_are_skipped() {
    let fx = Fx::new();
    gh_ok(&fx);
    fx.fake.on(VIEW, state("MERGED"));
    let archived = fx.pr_card("testing");
    fx.store
        .write(|tx| task_ops::archive(tx, &archived, true, "tester", None))
        .unwrap();
    let bare = card_with(&fx, "testing", &[]);
    assert!(fx.svc.sweep_merged_prs().is_empty());
    assert_eq!(views(&fx, VIEW), 0);
    assert_eq!(status(&fx, &bare), "testing");
}

#[test]
fn a_card_with_a_review_queued_or_running_is_left_to_that_review() {
    let fx = Fx::new();
    gh_ok(&fx);
    fx.fake.on(VIEW, state("MERGED"));
    let id = fx.pr_card("testing");
    fx.svc
        .submit(&id, "default", "a card", Mode::Button)
        .unwrap();
    assert!(fx.svc.sweep_merged_prs().is_empty());
    assert_eq!(views(&fx, VIEW), 0);
    assert_eq!(status(&fx, &id), "testing");
}

#[test]
fn nothing_is_read_while_automation_is_paused_or_without_a_github_user() {
    let fx = Fx::new();
    gh_ok(&fx);
    fx.fake.on(VIEW, state("MERGED"));
    let id = fx.pr_card("testing");
    fx.store
        .write(|tx| store_settings::update_settings(tx, &[("automation_paused", 1)]))
        .unwrap();
    assert!(fx.svc.sweep_merged_prs().is_empty());
    assert_eq!(views(&fx, VIEW), 0);
    assert_eq!(status(&fx, &id), "testing");

    let mut fx = Fx::new();
    gh_ok(&fx);
    fx.fake.on(VIEW, state("MERGED"));
    let id = fx.pr_card("testing");
    let mut cfg = fx.svc.cfg.clone();
    cfg.gh_user = None;
    fx.svc = crate::review::queue::ReviewService::new(
        fx.store.clone(),
        fx.fake.clone(),
        fx.hub.clone(),
        cfg,
        fx.dir.path().join("att"),
        crate::load::LoadGate::idle(),
        crate::usage_gates::UsageGates::off(),
    );
    assert!(fx.svc.sweep_merged_prs().is_empty());
    assert_eq!(views(&fx, VIEW), 0);
    assert_eq!(status(&fx, &id), "testing");
}

#[test]
fn with_prs_in_two_repos_only_the_project_repos_pr_counts() {
    let fx = Fx::new();
    gh_ok(&fx);
    project_origin(&fx, "bot/r");
    // The other repo's PR comes first and is merged; the project's own is still open.
    let id = card_with(&fx, "testing", &[OTHER, PR]);
    fx.fake.on(OTHER_VIEW, state("MERGED"));
    fx.fake.once(VIEW, state("OPEN"));
    fx.fake.on(VIEW, state("MERGED"));

    assert!(fx.svc.sweep_merged_prs().is_empty());
    assert_eq!(status(&fx, &id), "testing");
    assert_eq!(views(&fx, OTHER_VIEW), 0);

    assert_eq!(fx.svc.sweep_merged_prs(), vec![id.clone()]);
    assert_eq!(status(&fx, &id), "done");
    let last = rows(&fx, &id).last().unwrap().clone();
    assert_eq!(
        last.comment.as_deref(),
        Some("✅ PR #7 was merged on GitHub")
    );
}

#[test]
fn a_card_with_only_another_repos_pr_is_never_moved() {
    let fx = Fx::new();
    gh_ok(&fx);
    project_origin(&fx, "bot/r");
    let id = card_with(&fx, "testing", &[OTHER]);
    fx.fake.on(OTHER_VIEW, state("MERGED"));
    assert!(fx.svc.sweep_merged_prs().is_empty());
    assert_eq!(views(&fx, OTHER_VIEW), 0);
    assert_eq!(status(&fx, &id), "testing");
}

#[test]
fn the_agent_status_pr_comes_before_the_links() {
    let fx = Fx::new();
    gh_ok(&fx);
    let id = card_with(&fx, "testing", &[OTHER]);
    fx.store
        .write(|tx| {
            let s = crate::store::agent_status::NewAgentStatus {
                state: "working".into(),
                pr_url: Some(PR.into()),
                ci: "none".into(),
                ..Default::default()
            };
            crate::store::agent_status::set(tx, &id, &s, "worker").map(|_| ())
        })
        .unwrap();
    fx.fake.on(VIEW, state("MERGED"));
    fx.fake.on(OTHER_VIEW, state("OPEN"));
    assert_eq!(fx.svc.sweep_merged_prs(), vec![id.clone()]);
    assert_eq!(views(&fx, OTHER_VIEW), 0);
}

#[test]
fn a_card_moved_by_someone_else_meanwhile_is_not_moved_again() {
    let fx = Fx::new();
    gh_ok(&fx);
    let id = fx.pr_card("testing");
    let store = fx.store.clone();
    let moved = id.clone();
    fx.fake.on_fn(VIEW, move |_| {
        store
            .write(|tx| task_ops::move_to(tx, &moved, "blocked", "user", None, None, None))
            .unwrap();
        state("MERGED")
    });
    assert!(fx.svc.sweep_merged_prs().is_empty());
    assert_eq!(status(&fx, &id), "blocked");
}
