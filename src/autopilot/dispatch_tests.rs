use super::*;
use crate::autopilot::real_path;
use crate::autopilot::testutil::Fixture;
use crate::domain::worker::WorkerState;
use crate::ext::cmd::CmdOutput;
use crate::store::workers;

pub(super) fn se_list(repos: &[(&str, &str)]) -> CmdOutput {
    let items: Vec<_> = repos
        .iter()
        .map(|(path, project)| {
            serde_json::json!({"id": format!("w-{project}"), "project_id": project,
                "path": real_path(path), "is_primary": true})
        })
        .collect();
    CmdOutput::ok(serde_json::json!({"workspaces": items}).to_string())
}

/// Starting a worker works for any se project: each create answers with its own worktree.
pub(super) fn answer_creates(f: &Fixture) {
    for n in 1..=9 {
        let wt = f.dir.path().join(format!("wt-{n}"));
        f.fake.once(
            "/fake/bin/se worktree create",
            CmdOutput::ok(serde_json::json!({"path": wt}).to_string()),
        );
    }
    f.fake.on("/fake/bin/se layout run", CmdOutput::ok("{}"));
    f.fake.on("git -C", CmdOutput::fail(128, "no origin/HEAD"));
}

pub(super) fn enabled(f: &Fixture) {
    f.settings(&[("autopilot_enabled", 1)]);
}

pub(super) fn creates(f: &Fixture) -> Vec<String> {
    f.fake
        .calls()
        .into_iter()
        .filter(|c| c.contains("worktree create"))
        .collect()
}

#[test]
fn off_or_paused_does_nothing() {
    let f = Fixture::new();
    f.card("a", "approved");
    assert_eq!(run_dispatch(&f.ctx).result, "skip: the autopilot is off");
    enabled(&f);
    f.settings(&[("automation_paused", 1)]);
    assert_eq!(run_dispatch(&f.ctx).result, "skip: automation is paused");
    assert!(f.fake.calls().is_empty());
}

#[test]
fn se_unreachable_is_an_error_skip() {
    let f = Fixture::new();
    enabled(&f);
    f.fake.missing("/fake/bin/se");
    let r = run_dispatch(&f.ctx);
    assert!(
        r.result
            .starts_with("skip: super.engineering not reachable")
    );
    assert_eq!(r.error.as_deref(), Some(r.result.as_str()));
}

#[test]
fn approved_cards_start_in_pick_order_up_to_the_caps() {
    let f = Fixture::new();
    enabled(&f);
    f.settings(&[("max_workers_total", 3), ("max_workers_per_project", 2)]);
    let repo = f.project("demo", "normal");
    let low = f.card_in("demo", "low one", "approved", "low");
    let crit = f.card_in("demo", "critical one", "approved", "critical");
    let high = f.card_in("demo", "high one", "approved", "high");
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    answer_creates(&f);
    let r = run_dispatch(&f.ctx);
    assert_eq!(r.error, None);
    assert_eq!(
        r.result,
        format!("started {crit}, {high}"),
        "project cap 2 stops the third"
    );
    assert_eq!(f.status(&crit), "analyst");
    assert_eq!(f.status(&high), "analyst");
    assert_eq!(f.status(&low), "approved");
    assert_eq!(creates(&f).len(), 2);
    assert!(creates(&f)[0].contains("--label ".to_string().as_str()));
    assert!(creates(&f)[0].contains("critical one"));
    // a second run changes nothing: the project is at its cap
    assert_eq!(run_dispatch(&f.ctx).result, "nothing to start");
}

#[test]
fn the_total_cap_stops_every_project() {
    let f = Fixture::new();
    enabled(&f);
    f.settings(&[("max_workers_total", 1)]);
    let a = f.project("alpha", "normal");
    let b = f.project("bravo", "normal");
    f.card_in("alpha", "a", "approved", "normal");
    f.card_in("bravo", "b", "approved", "normal");
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&a, "se-a"), (&b, "se-b")]),
    );
    answer_creates(&f);
    let r = run_dispatch(&f.ctx);
    assert!(r.result.starts_with("started "));
    assert_eq!(creates(&f).len(), 1);
}

#[test]
fn a_waiting_high_project_gets_the_last_slot() {
    let f = Fixture::new();
    enabled(&f);
    f.settings(&[("max_workers_total", 2), ("max_workers_per_project", 2)]);
    let normal = f.project("alpha", "normal");
    let hot = f.project("hot", "high");
    // the normal project already runs one worker
    let running = f.card_in("alpha", "r", "in_progress", "normal");
    f.worker(&running, "alpha", WorkerState::Running, Some("/wt/r"));
    let n1 = f.card_in("alpha", "n1", "approved", "critical");
    let h1 = f.card_in("hot", "h1", "approved", "low");
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&normal, "se-a"), (&hot, "se-h")]),
    );
    answer_creates(&f);
    let r = run_dispatch(&f.ctx);
    assert_eq!(
        r.result,
        format!("started {h1}"),
        "the high project goes first, alpha is held"
    );
    assert_eq!(f.status(&n1), "approved");
}

#[test]
fn projects_with_a_problem_are_skipped_without_a_comment() {
    let f = Fixture::with(|c| c.gh_user = None);
    enabled(&f);
    let repo = f.project("demo", "normal");
    let card = f.card_in("demo", "a", "approved", "normal");
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    assert_eq!(run_dispatch(&f.ctx).result, "nothing to start");
    assert_eq!(f.status(&card), "approved");
    assert!(f.comments(&card).is_empty());
    assert!(creates(&f).is_empty());
}

#[test]
fn an_unregistered_repo_is_a_problem() {
    let f = Fixture::new();
    enabled(&f);
    f.project("demo", "normal");
    let card = f.card_in("demo", "a", "approved", "normal");
    f.fake.on("/fake/bin/se workspace list", se_list(&[]));
    assert_eq!(run_dispatch(&f.ctx).result, "nothing to start");
    assert_eq!(f.status(&card), "approved");
}

#[test]
fn excluded_projects_are_never_touched() {
    let f = Fixture::with(|c| c.exclude = vec!["demo".into()]);
    enabled(&f);
    let repo = f.project("demo", "normal");
    f.card_in("demo", "a", "approved", "normal");
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    assert_eq!(run_dispatch(&f.ctx).result, "nothing to start");
}

#[test]
fn a_failed_start_is_reported_and_the_next_card_still_goes() {
    let f = Fixture::new();
    enabled(&f);
    let repo = f.project("demo", "normal");
    let bad = f.card_in("demo", "bad", "approved", "critical");
    let good = f.card_in("demo", "good", "approved", "normal");
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    f.fake
        .once("/fake/bin/se worktree create", CmdOutput::fail(1, "boom"));
    let wt = f.dir.path().join("wt-ok");
    f.fake.once(
        "/fake/bin/se worktree create",
        CmdOutput::ok(serde_json::json!({"path": wt}).to_string()),
    );
    f.fake.on("/fake/bin/se layout run", CmdOutput::ok("{}"));
    f.fake.on("git -C", CmdOutput::ok("b"));
    let r = run_dispatch(&f.ctx);
    assert_eq!(r.result, format!("started {good}"));
    assert_eq!(
        r.error.as_deref(),
        Some(
            format!("{bad}: could not start a worker: se worktree create failed (1): boom")
                .as_str()
        )
    );
    assert_eq!(f.status(&bad), "approved");
    assert_eq!(f.ctx.store.read(workers::running).unwrap().len(), 1);
}

#[test]
fn reconcile_and_dead_workers_run_before_the_queue() {
    let f = Fixture::new();
    enabled(&f);
    f.settings(&[("max_workers_total", 1)]);
    let repo = f.project("demo", "normal");
    // a worker whose card went back to approved holds the only slot...
    let back = f.card_in("demo", "back", "approved", "low");
    let w = f.worker(&back, "demo", WorkerState::Running, Some("/wt/back"));
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    answer_creates(&f);
    let r = run_dispatch(&f.ctx);
    // ...it is cancelled, so the same card can be claimed again
    assert_eq!(f.worker_row(w).state, WorkerState::Cancelled);
    assert_eq!(
        r.result,
        format!("started {back}; released {back} (cancelled)")
    );
}

#[test]
fn the_se_map_is_cached_for_the_project_problem() {
    let f = Fixture::new();
    enabled(&f);
    let repo = f.project("demo", "normal");
    assert!(f.ctx.se_cache.get("se").is_none());
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    run_dispatch(&f.ctx);
    let cache = f.ctx.se_cache.get("se").unwrap();
    assert_eq!(cache[&real_path(&repo)], "se-demo");
}

#[test]
fn a_launch_failure_stops_the_pass() {
    let f = Fixture::new();
    enabled(&f);
    let repo = f.project("demo", "normal");
    let first = f.card_in("demo", "first", "approved", "critical");
    let second = f.card_in("demo", "second", "approved", "normal");
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    f.fake
        .once("/fake/bin/se layout run", CmdOutput::fail(2, "bad layout"));
    answer_creates(&f);
    let r = run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 1, "the second card is not tried");
    assert!(
        r.error
            .as_deref()
            .unwrap()
            .starts_with(&format!("{first}: could not start"))
    );
    assert_eq!(f.status(&first), "blocked");
    assert_eq!(f.status(&second), "approved");
}

#[test]
fn the_summary_lists_resumed_and_blocked_workers() {
    let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        summary(&[], &[], &ids(&["T-1"]), &ids(&["T-2"]), 0, None, 0, None),
        "resumed T-1 (worker gone); blocked T-2 (worker gone)"
    );
    assert_eq!(
        summary(&[], &[], &[], &[], 0, None, 0, None),
        "nothing to start"
    );
}
