use super::*;
use crate::ext::cmd::CmdOutput;
use crate::review::fixture::{Fx, PR};
use crate::store::history;
use crate::store::projects::{self, ProjectPatch};
use crate::store::task_ops::{self, NewTask};
use crate::store::tasks;

const MINE: &str = "https://github.com/bot/r/pull/2";

// --- described_pr -----------------------------------------------------------------------

#[test]
fn one_url_in_a_sentence_is_the_pr() {
    let text = "PR #2: https://github.com/bot/r/pull/2. Merged 2026-11-05.";
    assert_eq!(described_pr(text, None).as_deref(), Some(MINE));
    assert_eq!(described_pr(text, Some("bot/r")).as_deref(), Some(MINE));
}

#[test]
fn the_url_is_trimmed_to_the_pr() {
    for text in [
        "see https://github.com/bot/r/pull/2/files for the diff",
        "(https://github.com/bot/r/pull/2)",
        "https://github.com/bot/r/pull/2#issuecomment-1",
        "<https://github.com/bot/r/pull/2/>",
    ] {
        assert_eq!(described_pr(text, None).as_deref(), Some(MINE), "{text}");
    }
}

#[test]
fn the_same_pr_twice_counts_once() {
    let text = "https://github.com/bot/r/pull/2 and again https://github.com/bot/r/pull/2.";
    assert_eq!(described_pr(text, Some("bot/r")).as_deref(), Some(MINE));
}

#[test]
fn several_prs_say_nothing() {
    let text = "https://github.com/bot/r/pull/2 then https://github.com/bot/r/pull/3";
    assert_eq!(described_pr(text, Some("bot/r")), None);
    assert_eq!(described_pr(text, None), None);
}

#[test]
fn only_the_project_repo_counts_when_known() {
    let text = "Ours: https://github.com/bot/r/pull/2, like https://github.com/x/y/pull/9";
    assert_eq!(described_pr(text, Some("BOT/R")).as_deref(), Some(MINE));
    // Without the project repo the two are ambiguous.
    assert_eq!(described_pr(text, None), None);
    // A PR of another repo alone is not the card's.
    assert_eq!(
        described_pr("https://github.com/x/y/pull/9", Some("bot/r")),
        None
    );
}

#[test]
fn no_url_says_nothing() {
    assert_eq!(described_pr("", None), None);
    assert_eq!(described_pr("Builds on #69 (issue)", None), None);
    assert_eq!(
        described_pr("https://github.com/bot/r/issues/2", None),
        None
    );
}

// --- link_described_prs -----------------------------------------------------------------

fn card(fx: &Fx, status: &str, description: &str) -> String {
    fx.store
        .write(|tx| {
            let mut n = NewTask::new("a card", "default");
            n.status = status.into();
            n.description = description.into();
            task_ops::create(tx, &n, "tester")
        })
        .unwrap()
}

fn pr_links(fx: &Fx, id: &str) -> Vec<String> {
    fx.store
        .read(|c| tasks::get_required(c, &fx.svc.att_dir, id, Some(0)))
        .unwrap()
        .links
        .into_iter()
        .filter(|l| l.type_ == "pr")
        .map(|l| l.value)
        .collect()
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

fn project_path(fx: &Fx, path: &str) {
    fx.store
        .write(|tx| {
            let p = ProjectPatch {
                path: Some(path.into()),
                ..ProjectPatch::default()
            };
            projects::update(tx, "default", &p).map(|_| ())
        })
        .unwrap();
}

#[test]
fn a_testing_card_gets_the_pr_of_its_description_once() {
    let mut fx = Fx::new();
    let id = card(
        &fx,
        "testing",
        "PR #2: https://github.com/bot/r/pull/2. Merged.",
    );
    fx.drain_live();
    assert_eq!(fx.svc.link_described_prs(), vec![id.clone()]);
    assert_eq!(pr_links(&fx, &id), vec![MINE.to_string()]);
    assert_eq!(
        review_comments(&fx, &id),
        vec!["🔗 PR #2 linked from the description".to_string()]
    );
    let live = fx.drain_live();
    assert!(
        live.iter()
            .any(|m| m["type"] == "task" && m["id"] == id.as_str() && m["action"] == "link"),
        "{live:?}"
    );
    // The card has a PR now: the next sweep leaves it alone.
    assert!(fx.svc.link_described_prs().is_empty());
    assert_eq!(review_comments(&fx, &id).len(), 1);
}

#[test]
fn a_uat_card_is_linked_too() {
    let fx = Fx::new();
    let id = card(&fx, "uat", "https://github.com/bot/r/pull/2");
    assert_eq!(fx.svc.link_described_prs(), vec![id.clone()]);
    assert_eq!(pr_links(&fx, &id), vec![MINE.to_string()]);
}

#[test]
fn other_columns_are_left_alone() {
    let fx = Fx::new();
    for status in ["backlog", "in_progress", "blocked", "done"] {
        card(&fx, status, "https://github.com/bot/r/pull/2");
    }
    assert!(fx.svc.link_described_prs().is_empty());
}

#[test]
fn a_card_with_a_pr_keeps_it() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    fx.store
        .write(|tx| {
            let p = crate::store::task_ops::TaskPatch {
                description: Some("old: https://github.com/bot/r/pull/2".into()),
                ..Default::default()
            };
            task_ops::update_fields(tx, &id, &p, "tester")
        })
        .unwrap();
    assert!(fx.svc.link_described_prs().is_empty());
    assert_eq!(pr_links(&fx, &id), vec![PR.to_string()]);
}

#[test]
fn a_card_whose_worker_reported_a_pr_keeps_it() {
    let fx = Fx::new();
    let id = card(&fx, "testing", "https://github.com/bot/r/pull/2");
    fx.store
        .write(|tx| {
            let s = crate::store::agent_status::NewAgentStatus {
                state: "idle".into(),
                pr_url: Some(PR.into()),
                ci: "none".into(),
                ..Default::default()
            };
            crate::store::agent_status::set(tx, &id, &s, "worker").map(|_| ())
        })
        .unwrap();
    assert!(fx.svc.link_described_prs().is_empty());
    assert!(pr_links(&fx, &id).is_empty());
}

#[test]
fn archived_and_ambiguous_cards_are_left_alone() {
    let fx = Fx::new();
    let archived = card(&fx, "testing", "https://github.com/bot/r/pull/2");
    fx.store
        .write(|tx| task_ops::archive(tx, &archived, true, "tester", None))
        .unwrap();
    card(
        &fx,
        "testing",
        "https://github.com/bot/r/pull/2 https://github.com/bot/r/pull/3",
    );
    card(&fx, "testing", "no link here");
    assert!(fx.svc.link_described_prs().is_empty());
}

#[test]
fn nothing_while_automation_is_paused() {
    let fx = Fx::new();
    let id = card(&fx, "testing", "https://github.com/bot/r/pull/2");
    fx.set(&[("automation_paused", 1)]);
    assert!(fx.svc.link_described_prs().is_empty());
    assert!(pr_links(&fx, &id).is_empty());
}

#[test]
fn the_project_repo_picks_its_own_pr() {
    let fx = Fx::new();
    project_path(&fx, "/repo");
    fx.fake.on(
        "git -C /repo remote get-url origin",
        CmdOutput::ok("git@github.com:bot/r.git\n"),
    );
    let id = card(
        &fx,
        "testing",
        "https://github.com/x/y/pull/9 then https://github.com/bot/r/pull/2",
    );
    let other = card(&fx, "testing", "https://github.com/x/y/pull/9");
    assert_eq!(fx.svc.link_described_prs(), vec![id.clone()]);
    assert_eq!(pr_links(&fx, &id), vec![MINE.to_string()]);
    assert!(pr_links(&fx, &other).is_empty());
    // One `git remote get-url` per project, not per card.
    let reads = fx
        .fake
        .calls()
        .into_iter()
        .filter(|c| c.contains("remote get-url"))
        .count();
    assert_eq!(reads, 1);
}

#[test]
fn every_project_is_swept() {
    let fx = Fx::new();
    fx.store
        .write(|tx| projects::create(tx, &projects::NewProject::new("other", "Other")).map(|_| ()))
        .unwrap();
    let id = fx
        .store
        .write(|tx| {
            let mut n = NewTask::new("a card", "other");
            n.status = "testing".into();
            n.description = "https://github.com/bot/r/pull/2".into();
            task_ops::create(tx, &n, "tester")
        })
        .unwrap();
    assert_eq!(fx.svc.link_described_prs(), vec![id]);
}

#[test]
fn a_described_pr_already_merged_ends_in_done_in_the_same_tick() {
    let fx = Fx::new();
    fx.fake
        .on("gh auth token --user bot", CmdOutput::ok("tok\n"));
    fx.fake.on(
        &format!("gh pr view {MINE} --json state"),
        CmdOutput::ok(r#"{"state":"MERGED"}"#),
    );
    let id = card(
        &fx,
        "testing",
        "PR #2: https://github.com/bot/r/pull/2. Merged.",
    );
    // The order of the 60 s sweep (review/serve.rs).
    assert_eq!(fx.svc.link_described_prs(), vec![id.clone()]);
    assert_eq!(fx.svc.sweep_merged_prs(), vec![id.clone()]);
    let task = fx
        .store
        .read(|c| tasks::get_required(c, &fx.svc.att_dir, &id, Some(0)))
        .unwrap();
    assert_eq!(task.status, "done");
}

// --- only record cards: a PR cited by a worked card is context, not its PR ------------------

const CITED: &str = "follow-up of https://github.com/bot/r/pull/2";

fn agent_status_without_pr(fx: &Fx, id: &str) {
    fx.store
        .write(|tx| {
            let s = crate::store::agent_status::NewAgentStatus {
                state: "idle".into(),
                ci: "none".into(),
                ..Default::default()
            };
            crate::store::agent_status::set(tx, id, &s, "worker").map(|_| ())
        })
        .unwrap();
}

#[test]
fn a_card_with_an_agent_status_is_left_alone() {
    let fx = Fx::new();
    // The worker moved to Testing and links its PR right after.
    let id = card(&fx, "testing", CITED);
    agent_status_without_pr(&fx, &id);
    assert!(fx.svc.link_described_prs().is_empty());
    assert!(pr_links(&fx, &id).is_empty());
    assert!(review_comments(&fx, &id).is_empty());
}

#[test]
fn a_card_with_a_worker_row_is_left_alone() {
    let fx = Fx::new();
    let id = card(&fx, "testing", CITED);
    fx.store
        .write(|tx| {
            let w = crate::store::workers::NewWorker::claim(&id, "default", "2026-01-01T00:00:00");
            crate::store::workers::insert(tx, &w).map(|_| ())
        })
        .unwrap();
    assert!(fx.svc.link_described_prs().is_empty());
    assert!(pr_links(&fx, &id).is_empty());
}

#[test]
fn a_card_that_sat_in_another_column_is_left_alone() {
    let fx = Fx::new();
    // Worked on by hand or by an interactive session: no worker row, no agent status.
    for from in ["backlog", "todo", "in_progress", "blocked", "done"] {
        let id = card(&fx, from, CITED);
        fx.store
            .write(|tx| task_ops::move_to(tx, &id, "testing", "tester", None, None, None))
            .unwrap();
        assert!(fx.svc.link_described_prs().is_empty(), "{from}");
        assert!(pr_links(&fx, &id).is_empty(), "{from}");
    }
}

#[test]
fn a_record_card_moved_between_testing_and_uat_is_still_linked() {
    let fx = Fx::new();
    let id = card(&fx, "testing", "PR #2: https://github.com/bot/r/pull/2");
    fx.store
        .write(|tx| task_ops::move_to(tx, &id, "uat", "tester", None, None, None))
        .unwrap();
    assert_eq!(fx.svc.link_described_prs(), vec![id.clone()]);
    assert_eq!(pr_links(&fx, &id), vec![MINE.to_string()]);
}

#[test]
fn a_merged_pr_cited_by_a_worked_card_does_not_close_it() {
    let fx = Fx::new();
    fx.fake
        .on("gh auth token --user bot", CmdOutput::ok("tok\n"));
    fx.fake.on(
        &format!("gh pr view {MINE} --json state"),
        CmdOutput::ok(r#"{"state":"MERGED"}"#),
    );
    let id = card(&fx, "in_progress", CITED);
    fx.store
        .write(|tx| task_ops::move_to(tx, &id, "testing", "worker", None, None, None))
        .unwrap();
    // The order of the 60 s sweep (review/serve.rs).
    assert!(fx.svc.link_described_prs().is_empty());
    assert!(fx.svc.sweep_merged_prs().is_empty());
    let task = fx
        .store
        .read(|c| tasks::get_required(c, &fx.svc.att_dir, &id, Some(0)))
        .unwrap();
    assert_eq!(task.status, "testing");
    assert!(pr_links(&fx, &id).is_empty());
}
