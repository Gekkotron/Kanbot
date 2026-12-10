//! Auto-refill inside a dispatcher run (docs/BEHAVIOR.md, A.1.8 step 3).

use super::*;
use crate::autopilot::testutil::Fixture;
use crate::store::projects::{self, ProjectPatch};
use crate::store::task_ops::{self, NewTask};
use tests::{answer_creates, enabled, se_list};

fn ready(f: &Fixture, project: &str, title: &str, priority: &str) -> String {
    f.ctx
        .store
        .write(|tx| {
            let mut n = NewTask::new(title, project);
            n.priority = priority.into();
            n.acceptance = "it works".into();
            task_ops::create(tx, &n, "tester")
        })
        .expect("create card")
}

fn auto_refill(f: &Fixture, project: &str, min: i64) {
    let patch = ProjectPatch {
        auto_refill: Some(true),
        refill_min: Some(min),
        ..Default::default()
    };
    f.ctx
        .store
        .write(|tx| projects::update(tx, project, &patch).map(|_| ()))
        .unwrap();
}

#[test]
fn promoted_cards_are_claimed_in_the_same_run_within_the_caps() {
    let f = Fixture::new();
    enabled(&f);
    f.settings(&[("max_workers_total", 4), ("max_workers_per_project", 2)]);
    let repo = f.project("demo", "normal");
    auto_refill(&f, "demo", 3);
    let waiting = f.card_in("demo", "already approved", "approved", "low");
    let a = ready(&f, "demo", "a", "critical");
    let b = ready(&f, "demo", "b", "high");
    let c = ready(&f, "demo", "c", "low");
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    answer_creates(&f);
    let r = run_dispatch(&f.ctx);
    assert_eq!(r.error, None);
    assert_eq!(
        r.result,
        format!("refilled 2 (demo 2); started {a}, {b}"),
        "two promoted up to 3 Approved, then the project cap 2"
    );
    assert_eq!(f.status(&c), "backlog", "the minimum was reached");
    assert_eq!(f.status(&waiting), "approved", "the cap stopped the third");
    assert!(f.comments(&a).contains(&(
        "autopilot".into(),
        "autopilot: auto-refill (Approved below 3)".into()
    )));
    // The two workers took the promoted cards; Approved is down to 1, so the next run
    // promotes again, and the cap keeps the new cards waiting.
    let r = run_dispatch(&f.ctx);
    assert_eq!(r.result, "refilled 1 (demo 1)");
    assert_eq!(f.status(&c), "approved");
}

#[test]
fn projects_that_do_not_ask_or_cannot_start_keep_their_backlog() {
    let f = Fixture::with(|c| c.exclude = vec!["skipped".into()]);
    enabled(&f);
    let mut cards = Vec::new();
    let mut se = Vec::new();
    for id in ["off", "skipped", "gone", "norepo"] {
        let repo = f.project(id, "normal");
        if id != "off" {
            auto_refill(&f, id, 5);
        }
        se.push((repo, format!("se-{id}")));
        cards.push(ready(&f, id, "ready", "high"));
    }
    f.ctx
        .store
        .write(|tx| {
            projects::archive(tx, "gone", true)?;
            tx.execute("UPDATE projects SET path=NULL WHERE id='norepo'", [])?;
            Ok(())
        })
        .unwrap();
    let se: Vec<(&str, &str)> = se.iter().map(|(r, p)| (r.as_str(), p.as_str())).collect();
    f.fake.on("/fake/bin/se workspace list", se_list(&se));
    answer_creates(&f);
    assert_eq!(run_dispatch(&f.ctx).result, "nothing to start");
    for id in &cards {
        assert_eq!(f.status(id), "backlog", "{id}");
    }
}

#[test]
fn nothing_is_promoted_while_the_autopilot_is_off_or_paused() {
    let f = Fixture::new();
    let repo = f.project("demo", "normal");
    auto_refill(&f, "demo", 5);
    let a = ready(&f, "demo", "a", "high");
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    assert_eq!(run_dispatch(&f.ctx).result, "skip: the autopilot is off");
    enabled(&f);
    f.settings(&[("automation_paused", 1)]);
    assert_eq!(run_dispatch(&f.ctx).result, "skip: automation is paused");
    assert_eq!(f.status(&a), "backlog");
}
