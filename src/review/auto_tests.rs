use std::time::{Duration, Instant};

use super::*;
use crate::ext::cmd::CmdOutput;
use crate::review::fixture::{Fx, PR};
use crate::store::{settings as store_settings, task_ops};

const PASS: &str = r#"[{"name":"ci","state":"SUCCESS","bucket":"pass"}]"#;

fn task(fx: &Fx, id: &str) -> Task {
    fx.store
        .read(|c| tasks::get_required(c, &fx.svc.att_dir, id, Some(0)))
        .unwrap()
}

fn refusal(fx: &Fx, id: &str) -> Option<String> {
    let t = task(fx, id);
    fx.store.read(|c| fx.svc.refusal(c, &t)).unwrap()
}

fn auto_ready(fx: &Fx) -> String {
    let id = fx.pr_card("testing");
    fx.auto_merge(true);
    fx.agent_ci(&id, "success");
    id
}

#[test]
fn refusal_reasons_in_order() {
    let fx = Fx::new();
    let id = fx.pr_card("approved");
    assert_eq!(
        refusal(&fx, &id).as_deref(),
        Some("card must be in testing (is approved)")
    );
    let no_pr = fx.store.write(|tx| {
        let mut n = task_ops::NewTask::new("no pr", "default");
        n.status = "testing".into();
        task_ops::create(tx, &n, "tester")
    });
    let no_pr = no_pr.unwrap();
    assert_eq!(
        refusal(&fx, &no_pr).as_deref(),
        Some("card has no PR (agent status or pr link)")
    );
    let ok = fx.pr_card("testing");
    assert_eq!(refusal(&fx, &ok), None);
    fx.store
        .write(|tx| task_ops::archive(tx, &ok, true, "tester", None))
        .unwrap();
    assert_eq!(refusal(&fx, &ok).as_deref(), Some("card is archived"));
    fx.store
        .write(|tx| task_ops::archive(tx, &ok, false, "tester", None))
        .unwrap();
    fx.submit(&ok);
    assert_eq!(
        refusal(&fx, &ok).as_deref(),
        Some("a review is already queued or running for this card")
    );
}

#[test]
fn the_agent_status_pr_url_wins_over_the_link() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    assert_eq!(pr_url_for(&task(&fx, &id)).as_deref(), Some(PR));
    fx.store
        .write(|tx| {
            let s = crate::store::agent_status::NewAgentStatus {
                state: "working".into(),
                pr_url: Some("https://github.com/bot/r/pull/9".into()),
                ci: "none".into(),
                ..Default::default()
            };
            crate::store::agent_status::set(tx, &id, &s, "w").map(|_| ())
        })
        .unwrap();
    assert_eq!(
        pr_url_for(&task(&fx, &id)).as_deref(),
        Some("https://github.com/bot/r/pull/9")
    );
}

#[test]
fn a_missing_github_user_refuses_with_its_reason() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    let mut cfg = fx.svc.cfg.clone();
    cfg.gh_user = None;
    let svc = ReviewService::new(
        fx.store.clone(),
        fx.fake.clone(),
        fx.hub.clone(),
        cfg,
        fx.svc.att_dir.clone(),
        crate::load::LoadGate::idle(),
        crate::usage_gates::UsageGates::off(),
    );
    let t = task(&fx, &id);
    let reason = fx.store.read(|c| svc.refusal(c, &t)).unwrap();
    assert_eq!(
        reason.as_deref(),
        Some("set KANBAN_GH_USER to the GitHub account the workers push as")
    );
    assert!(!svc.maybe_auto_review(&id, None));
}

#[test]
fn a_green_worker_in_an_auto_merge_project_starts_an_auto_review() {
    let fx = Fx::new();
    let id = auto_ready(&fx);
    assert!(fx.svc.maybe_auto_review(&id, None));
    assert_eq!(fx.spawned(), [format!("/opt/kanbot review {id} auto")]);
    let anchor = task(&fx, &id).moved_at;
    let fired = fx
        .store
        .read(|c| command_ops::last_fired(c, AUTO_KEY, &id, &anchor))
        .unwrap();
    assert!(fired.is_some());
}

#[test]
fn it_fires_once_per_stay_in_testing() {
    let fx = Fx::new();
    let id = auto_ready(&fx);
    assert!(fx.svc.maybe_auto_review(&id, None));
    fx.fake.release(4000, Some(0));
    fx.svc.tick();
    // The review ended, the card is still in the same stay: no second review.
    assert!(!fx.svc.maybe_auto_review(&id, None));
    assert_eq!(fx.spawned().len(), 1);
    // A new stay in Testing has a new anchor.
    fx.store
        .write(|tx| {
            tx.execute(
                "UPDATE tasks SET moved_at='2026-12-09T00:00:00+00:00' WHERE id=?1",
                [&id],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(fx.svc.maybe_auto_review(&id, None));
    assert_eq!(fx.spawned().len(), 2);
}

#[test]
fn the_gate_needs_every_condition() {
    let fx = Fx::new();
    // Not an auto-merge project.
    let id = fx.pr_card("testing");
    fx.agent_ci(&id, "success");
    assert!(!fx.svc.maybe_auto_review(&id, None));
    fx.auto_merge(true);
    // CI not green.
    fx.agent_ci(&id, "pending");
    assert!(!fx.svc.maybe_auto_review(&id, None));
    // Not in Testing.
    let other = fx.pr_card("approved");
    fx.agent_ci(&other, "success");
    assert!(!fx.svc.maybe_auto_review(&other, None));
    // Unknown card.
    assert!(!fx.svc.maybe_auto_review("T-999", None));
    // Paused.
    fx.agent_ci(&id, "success");
    fx.set(&[("automation_paused", 1)]);
    assert!(!fx.svc.maybe_auto_review(&id, None));
    assert!(fx.spawned().is_empty());
    fx.set(&[("automation_paused", 0)]);
    assert!(fx.svc.maybe_auto_review(&id, None));
}

#[test]
fn a_card_with_a_queued_review_is_not_reviewed_twice() {
    let fx = Fx::new();
    let id = auto_ready(&fx);
    fx.submit(&id);
    assert!(!fx.svc.maybe_auto_review(&id, None));
}

#[test]
fn github_ci_counts_only_for_the_cards_current_pr() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    fx.auto_merge(true);
    assert!(!fx.svc.maybe_auto_review(&id, Some((PR, "pending"))));
    assert!(!fx.svc.maybe_auto_review(&id, Some((PR, "none"))));
    assert!(
        !fx.svc
            .maybe_auto_review(&id, Some(("https://github.com/bot/r/pull/99", "success")))
    );
    assert!(fx.svc.maybe_auto_review(&id, Some((PR, "success"))));
}

#[test]
fn candidates_are_testing_cards_of_auto_merge_projects_not_yet_reviewed() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    assert!(fx.svc.github_candidates(None).unwrap().is_empty());
    fx.auto_merge(true);
    assert_eq!(
        fx.svc.github_candidates(None).unwrap(),
        [(id.clone(), PR.to_string())]
    );
    assert_eq!(fx.svc.github_candidates(Some("T-999")).unwrap(), []);
    assert_eq!(fx.svc.github_candidates(Some(&id)).unwrap().len(), 1);
    // A green worker status triggers on its own.
    fx.agent_ci(&id, "success");
    assert!(fx.svc.github_candidates(None).unwrap().is_empty());
    fx.agent_ci(&id, "pending");
    assert_eq!(fx.svc.github_candidates(None).unwrap().len(), 1);
    // Already fired for this stay.
    let anchor = task(&fx, &id).moved_at;
    fx.store
        .write(|tx| command_ops::record_firing(tx, AUTO_KEY, &id, &anchor))
        .unwrap();
    assert!(fx.svc.github_candidates(None).unwrap().is_empty());
    // Paused.
    let fx2 = Fx::new();
    fx2.pr_card("testing");
    fx2.auto_merge(true);
    fx2.set(&[("automation_paused", 1)]);
    assert!(fx2.svc.github_candidates(None).unwrap().is_empty());
}

#[test]
fn the_sweep_reviews_the_cards_whose_pr_is_green_on_github() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    fx.auto_merge(true);
    fx.fake.once("gh auth token -u bot", CmdOutput::ok("tok\n"));
    fx.fake.on("gh pr checks", CmdOutput::ok(PASS));
    assert_eq!(fx.svc.sweep_github_ci(None), std::slice::from_ref(&id));
    assert_eq!(fx.spawned(), [format!("/opt/kanbot review {id} auto")]);
    assert!(
        fx.fake
            .calls()
            .contains(&format!("gh pr checks {PR} --json name,state,bucket,link"))
    );
    // Nothing left to do.
    assert!(fx.svc.sweep_github_ci(None).is_empty());
}

#[test]
fn the_sweep_fails_closed() {
    let failing = [
        CmdOutput::ok(r#"[{"bucket":"fail"}]"#),
        CmdOutput::ok(r#"[{"bucket":"pending"}]"#),
        CmdOutput::ok("[]"),
        CmdOutput::fail(1, "HTTP 502"),
    ];
    for out in failing {
        let fx = Fx::new();
        fx.pr_card("testing");
        fx.auto_merge(true);
        fx.fake.once("gh auth token -u bot", CmdOutput::ok("tok\n"));
        fx.fake.on("gh pr checks", out);
        assert!(fx.svc.sweep_github_ci(None).is_empty());
        assert!(fx.spawned().is_empty());
    }
    // No gh login at all.
    let fx = Fx::new();
    fx.pr_card("testing");
    fx.auto_merge(true);
    fx.fake
        .once("gh auth token -u bot", CmdOutput::fail(1, "not logged in"));
    assert!(fx.svc.sweep_github_ci(None).is_empty());
    assert!(fx.spawned().is_empty());
}

#[test]
fn check_github_soon_runs_in_the_background() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    fx.auto_merge(true);
    fx.fake.once("gh auth token -u bot", CmdOutput::ok("tok\n"));
    fx.fake.on("gh pr checks", CmdOutput::ok(PASS));
    fx.svc.check_github_soon(&id);
    let until = Instant::now() + Duration::from_secs(5);
    while fx.spawned().is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(fx.spawned(), [format!("/opt/kanbot review {id} auto")]);
}

#[test]
fn the_hooks_route_to_the_service() {
    use crate::hooks::Hooks;
    use crate::review::hooks::ReviewHooks;
    let fx = Fx::new();
    let id = auto_ready(&fx);
    let hooks = ReviewHooks::new(fx.svc.clone());
    assert!(hooks.maybe_auto_review(&id));
    // A second card waits for the one reviewer; raising the limit starts it.
    let id2 = auto_ready(&fx);
    assert!(hooks.maybe_auto_review(&id2));
    assert_eq!(fx.spawned().len(), 1);
    fx.store
        .write(|tx| store_settings::update_settings(tx, &[("max_reviewers", 2)]))
        .unwrap();
    hooks.apply_review_limit(2);
    assert_eq!(fx.spawned().len(), 2);
}
