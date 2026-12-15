//! A project's own GitHub account (docs/BEHAVIOR.md, B.1.9): its workers' brief, its
//! project problem and the sync's GitHub calls use it; other projects keep the default.

use std::collections::HashMap;

use super::discover::{NO_GH_USER, discover};
use super::launchers::{View, Views};
use super::real_path;
use super::sync::run_sync;
use super::sync_fixture::{agent_rules, setup};
use super::testutil::Fixture;
use crate::domain::launcher::SE;
use crate::ext::cmd::CmdOutput;
use crate::ext::launcher::ProjectMeta;
use crate::store::projects::{self, ProjectPatch};
use crate::store::tasks;

const PR: &str = "https://github.com/o/r/pull/7";

fn set_account(f: &Fixture, project: &str, user: &str) {
    f.ctx
        .store
        .write(|tx| {
            projects::update(
                tx,
                project,
                &ProjectPatch {
                    gh_user: Some(user.into()),
                    ..Default::default()
                },
            )
        })
        .unwrap();
}

fn views(repos: &[&str]) -> Views {
    let primaries: HashMap<String, String> = repos
        .iter()
        .enumerate()
        .map(|(i, r)| (real_path(r), format!("se-{i}")))
        .collect();
    let meta = primaries
        .values()
        .map(|id| {
            (
                id.clone(),
                ProjectMeta {
                    workspace_id: Some("ws".into()),
                    blank_worktree_creation: Some("available".into()),
                },
            )
        })
        .collect();
    Views(vec![(SE, Ok(View { primaries, meta }))])
}

#[test]
fn a_project_with_its_own_account_needs_no_board_default() {
    let f = Fixture::with(|c| c.gh_user = None);
    let own = f.project("own", "normal");
    let plain = f.project("plain", "normal");
    set_account(&f, "own", "alt");
    let list = discover(&f.ctx, &views(&[&own, &plain])).unwrap();
    let get = |id: &str| list.iter().find(|p| p.id == id).unwrap();
    assert_eq!(
        (get("own").problem.as_deref(), get("own").gh_user.as_deref()),
        (None, Some("alt"))
    );
    assert_eq!(get("plain").problem.as_deref(), Some(NO_GH_USER));
}

#[test]
fn the_board_default_applies_to_a_project_without_its_own() {
    let f = Fixture::new();
    let own = f.project("own", "normal");
    let plain = f.project("plain", "normal");
    set_account(&f, "own", "alt");
    let list = discover(&f.ctx, &views(&[&own, &plain])).unwrap();
    let account = |id: &str| list.iter().find(|p| p.id == id).unwrap().gh_user.clone();
    assert_eq!(
        (account("own").as_deref(), account("plain").as_deref()),
        (Some("alt"), Some("bot"))
    );
}

#[test]
fn the_brief_pushes_as_the_project_account() {
    let f = Fixture::new();
    let repo = f.project("own", "normal");
    set_account(&f, "own", "alt");
    let id = f.card_in("own", "a card", "approved", "normal");
    let list = discover(&f.ctx, &views(&[&repo])).unwrap();
    let card = f
        .ctx
        .store
        .read(|c| tasks::get(c, &f.ctx.att_dir, &id, Some(0)))
        .unwrap()
        .unwrap();
    let own = list.iter().find(|p| p.id == "own").unwrap();
    let file = super::brief::write(
        &f.ctx,
        own,
        &card,
        crate::domain::provider::Provider::Claude,
    )
    .unwrap();
    let text = std::fs::read_to_string(file).unwrap();
    assert!(
        text.contains("GH_TOKEN=$(gh auth token --user alt)"),
        "{text}"
    );
    assert!(!text.contains("--user bot"), "{text}");
}

#[test]
fn the_sync_reads_a_card_pr_as_its_project_account() {
    let s = setup();
    set_account(&s.f, "demo", "alt");
    agent_rules(&s, "working", "implementing");
    s.f.fake
        .on("gh auth token --user alt", CmdOutput::ok("alt-tok\n"))
        .on("gh auth token", CmdOutput::ok("tok\n"))
        .on(
            "gh pr list --head feat/x",
            CmdOutput::ok(format!(r#"[{{"url":"{PR}"}}]"#)),
        )
        .on(
            &format!("gh pr view {PR}"),
            CmdOutput::ok(r#"{"number":7,"state":"OPEN","statusCheckRollup":[]}"#),
        );
    assert_eq!(run_sync(&s.f.ctx), "synced 1 card(s)");
    let specs = s.f.fake.specs();
    let gh_calls: Vec<_> = specs
        .iter()
        .filter(|c| c.line().starts_with("gh pr "))
        .collect();
    assert!(!gh_calls.is_empty());
    for c in gh_calls {
        assert!(
            c.env.iter().any(|(k, v)| k == "GH_TOKEN" && v == "alt-tok"),
            "{}",
            c.line()
        );
    }
    assert!(
        !s.f.fake
            .calls()
            .iter()
            .any(|c| c == "gh auth token --user bot"),
        "{:?}",
        s.f.fake.calls()
    );
}
