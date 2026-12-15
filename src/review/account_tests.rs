//! A project's own GitHub account (docs/BEHAVIOR.md, B.1.9) on the server side of the
//! review: the refusals, the CI sweep and the merged-PR sweep use it.

use std::sync::Arc;

use super::*;
use crate::autopilot::discover::NO_GH_USER;
use crate::ext::cmd::{CmdOutput, CmdSpec};
use crate::review::fixture::{Fx, PR};
use crate::store::projects::ProjectPatch;
use crate::store::tasks;

const PASS: &str = r#"[{"name":"ci","state":"SUCCESS","bucket":"pass"}]"#;

fn set_account(fx: &Fx, user: &str) {
    fx.store
        .write(|tx| {
            let p = ProjectPatch {
                gh_user: Some(user.into()),
                ..ProjectPatch::default()
            };
            projects::update(tx, "default", &p).map(|_| ())
        })
        .unwrap();
}

/// The fixture's service without a board default (`KANBAN_GH_USER` unset).
fn without_default(fx: &Fx) -> Arc<ReviewService> {
    let mut cfg = fx.svc.cfg.clone();
    cfg.gh_user = None;
    ReviewService::new(
        fx.store.clone(),
        fx.fake.clone(),
        fx.hub.clone(),
        cfg,
        fx.svc.att_dir.clone(),
        crate::load::LoadGate::idle(),
        crate::usage_gates::UsageGates::off(),
    )
}

fn token_of(spec: &CmdSpec) -> Option<String> {
    spec.env
        .iter()
        .find(|(k, _)| k == "GH_TOKEN")
        .map(|(_, v)| v.to_string_lossy().into_owned())
}

#[test]
fn a_project_account_stands_in_for_a_missing_board_default() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    fx.auto_merge(true);
    let svc = without_default(&fx);
    let t = fx
        .store
        .read(|c| tasks::get_required(c, &fx.svc.att_dir, &id, Some(0)))
        .unwrap();
    let refusal = |svc: &ReviewService| fx.store.read(|c| svc.refusal(c, &t)).unwrap();
    assert_eq!(refusal(&svc).as_deref(), Some(NO_GH_USER));
    set_account(&fx, "alt");
    assert_eq!(refusal(&svc), None);
    assert!(
        fx.store
            .read(|c| svc.auto_review_open(c, &t, true, true, false))
            .unwrap()
    );
    assert_eq!(svc.card_account(&id).as_deref(), Some("alt"));
}

#[test]
fn the_ci_sweep_reads_each_pr_as_its_project_account() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    fx.auto_merge(true);
    set_account(&fx, "alt");
    fx.fake
        .on("gh auth token -u alt", CmdOutput::ok("alt-tok\n"));
    fx.fake.on("gh pr checks", CmdOutput::ok(PASS));
    assert_eq!(fx.svc.sweep_github_ci(None), std::slice::from_ref(&id));
    let checks: Vec<_> = fx
        .fake
        .specs()
        .into_iter()
        .filter(|s| s.line().starts_with("gh pr checks"))
        .collect();
    assert!(!checks.is_empty());
    assert!(
        checks
            .iter()
            .all(|s| token_of(s).as_deref() == Some("alt-tok"))
    );
    assert!(
        !fx.fake
            .calls()
            .iter()
            .any(|c| c.starts_with("gh auth token -u bot")),
        "{:?}",
        fx.fake.calls()
    );
}

#[test]
fn the_merged_sweep_reads_as_the_project_account_without_a_board_default() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    set_account(&fx, "alt");
    let svc = without_default(&fx);
    fx.fake
        .on("gh auth token --user alt", CmdOutput::ok("alt-tok\n"));
    let view = format!("gh pr view {PR} --json state");
    fx.fake.on(&view, CmdOutput::ok(r#"{"state":"MERGED"}"#));
    assert_eq!(svc.sweep_merged_prs(), vec![id]);
    let read = fx
        .fake
        .specs()
        .into_iter()
        .find(|s| s.line() == view)
        .unwrap();
    assert_eq!(token_of(&read).as_deref(), Some("alt-tok"));
}

#[test]
fn the_merged_sweep_skips_a_card_without_any_account() {
    let fx = Fx::new();
    fx.pr_card("testing");
    let svc = without_default(&fx);
    assert!(svc.sweep_merged_prs().is_empty());
    assert!(
        !fx.fake.calls().iter().any(|c| c.starts_with("gh ")),
        "{:?}",
        fx.fake.calls()
    );
}
