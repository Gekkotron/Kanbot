use super::*;
use crate::autopilot::discover::ProjectInfo;
use crate::autopilot::testutil::Fixture;
use crate::store::blockers;
use crate::store::task_ops::{self, NewTask};

/// A Backlog card a worker could take: acceptance, size, nobody assigned.
pub(super) fn ready_card(f: &Fixture, project: &str, title: &str, priority: &str) -> String {
    card_with(f, project, title, |n| n.priority = priority.into())
}

pub(super) fn card_with(
    f: &Fixture,
    project: &str,
    title: &str,
    tweak: impl FnOnce(&mut NewTask),
) -> String {
    f.ctx
        .store
        .write(|tx| {
            let mut n = NewTask::new(title, project);
            n.acceptance = "it works".into();
            tweak(&mut n);
            task_ops::create(tx, &n, "tester")
        })
        .expect("create card")
}

fn task(f: &Fixture, id: &str) -> Task {
    f.ctx
        .store
        .read(|c| tasks::get_required(c, &f.ctx.att_dir, id, Some(0)))
        .unwrap()
}

fn info(id: &str, approved: usize, auto_refill: bool, refill_min: i64) -> ProjectInfo {
    let cand = crate::autopilot::caps::Candidate {
        project_id: id.into(),
        project_priority: "normal".into(),
        card_id: "T-999".into(),
        title: "x".into(),
        priority: "normal".into(),
        moved_at: String::new(),
    };
    ProjectInfo {
        id: id.into(),
        name: id.into(),
        path: None,
        priority: "normal".into(),
        max_workers: None,
        launcher: crate::domain::launcher::SE,
        description: String::new(),
        goal: String::new(),
        se_project: None,
        se_workspace: None,
        target: "main".into(),
        gh_user: Some("bot".into()),
        problem: None,
        approved: vec![cand; approved],
        auto_refill,
        refill_min,
    }
}

#[test]
fn agent_ready_needs_every_condition() {
    let f = Fixture::new();
    let ready = task(&f, &ready_card(&f, "default", "ok", "normal"));
    assert!(agent_ready(&ready, false));
    assert!(!agent_ready(&ready, true), "an open blocker keeps it");
    let not = |tweak: fn(&mut Task)| {
        let mut t = ready.clone();
        tweak(&mut t);
        agent_ready(&t, false)
    };
    assert!(!not(|t| t.acceptance = "  ".into()), "no acceptance");
    assert!(!not(|t| t.size = String::new()), "not sized");
    assert!(!not(|t| t.assignee = Some("user".into())), "the human's");
    assert!(!not(|t| t.assignee = Some("User".into())), "any case");
    assert!(!not(|t| t.external_blocker = Some("portal".into())));
    assert!(!not(|t| t.archived_at = Some("2026-12-01".into())));
    assert!(
        not(|t| t.assignee = Some("claude".into())),
        "an agent's card"
    );
    assert!(
        not(|t| t.external_blocker = Some(" ".into())),
        "a blank blocker"
    );
}

#[test]
fn pick_order_is_card_priority_then_oldest_move() {
    let f = Fixture::new();
    let mut cards = Vec::new();
    for (title, priority, moved) in [
        ("low", "low", "2026-01-01"),
        ("new high", "high", "2026-03-01"),
        ("old high", "high", "2026-02-01"),
        ("critical", "critical", "2026-04-01"),
    ] {
        let mut t = task(&f, &ready_card(&f, "default", title, priority));
        t.moved_at = moved.into();
        cards.push(t);
    }
    let titles = |v: Vec<Task>| v.into_iter().map(|t| t.title).collect::<Vec<_>>();
    assert_eq!(
        titles(pick(cards.clone(), &HashSet::new(), 3)),
        ["critical", "old high", "new high"]
    );
    let blocked: HashSet<String> = [cards[3].id.clone()].into();
    assert_eq!(
        titles(pick(cards, &blocked, 9)),
        ["old high", "new high", "low"]
    );
}

#[test]
fn wanted_is_the_gap_to_the_minimum_when_on() {
    assert_eq!(wanted(&info("a", 2, true, 5)), 3);
    assert_eq!(wanted(&info("a", 5, true, 5)), 0);
    assert_eq!(wanted(&info("a", 7, true, 5)), 0, "above the minimum");
    assert_eq!(wanted(&info("a", 0, false, 5)), 0, "off");
    let mut problem = info("a", 0, true, 5);
    problem.problem = Some("board project has no repo path".into());
    assert_eq!(wanted(&problem), 0, "a project with a problem");
}

#[test]
fn summary_counts_per_project() {
    assert_eq!(summary(&[]), None);
    let r = vec![
        ("nidoo".to_string(), vec!["T-1".into(), "T-2".into()]),
        ("pinson".to_string(), vec!["T-3".into()]),
    ];
    assert_eq!(
        summary(&r).as_deref(),
        Some("refilled 3 (nidoo 2, pinson 1)")
    );
}

#[test]
fn refill_skips_cards_that_are_not_agent_ready() {
    let f = Fixture::new();
    let ok = ready_card(&f, "default", "ok", "low");
    let no_acc = card_with(&f, "default", "no acceptance", |n| n.acceptance.clear());
    let no_size = card_with(&f, "default", "no size", |n| n.size.clear());
    let human = card_with(&f, "default", "upload", |n| {
        n.assignee = Some("user".into())
    });
    let ext = card_with(&f, "default", "wait", |n| {
        n.external_blocker = Some("Apple review".into())
    });
    let dep = ready_card(&f, "default", "after dep", "critical");
    let dep_of = card_with(&f, "default", "dependency", |n| n.status = "testing".into());
    let after_done = ready_card(&f, "default", "after done", "normal");
    let done = card_with(&f, "default", "done dep", |n| n.status = "done".into());
    let archived = ready_card(&f, "default", "archived", "critical");
    f.ctx
        .store
        .write(|tx| {
            blockers::set(tx, &dep, std::slice::from_ref(&dep_of), "tester")?;
            blockers::set(tx, &after_done, std::slice::from_ref(&done), "tester")?;
            task_ops::archive(tx, &archived, true, "tester", None)
        })
        .unwrap();
    let r = refill(&f.ctx, &[info("default", 0, true, 10)]);
    assert_eq!(
        r,
        [("default".to_string(), vec![after_done.clone(), ok.clone()])]
    );
    for id in [&no_acc, &no_size, &human, &ext, &dep, &archived] {
        assert_eq!(f.status(id), "backlog", "{id} stays");
    }
    assert_eq!(f.status(&ok), "approved");
    let last = f.comments(&ok).pop().unwrap();
    assert_eq!(
        last,
        (
            "autopilot".to_string(),
            "autopilot: auto-refill (Approved below 10)".to_string()
        )
    );
}

#[test]
fn refill_stops_at_the_minimum_and_skips_projects_that_do_not_ask() {
    let f = Fixture::new();
    let a = ready_card(&f, "default", "a", "high");
    let b = ready_card(&f, "default", "b", "normal");
    let r = refill(&f.ctx, &[info("default", 4, true, 5)]);
    assert_eq!(r, [("default".to_string(), vec![a])], "one short of 5");
    assert_eq!(f.status(&b), "backlog");
    assert!(
        refill(&f.ctx, &[info("default", 0, false, 5)]).is_empty(),
        "off"
    );
    assert_eq!(f.status(&b), "backlog");
}

#[test]
fn a_card_someone_moved_meanwhile_is_skipped() {
    let f = Fixture::new();
    let a = ready_card(&f, "default", "a", "high");
    let backlog = f
        .ctx
        .store
        .read(|c| {
            let q = ListQuery {
                status: Some("backlog"),
                ..ListQuery::default()
            };
            tasks::list(c, &f.ctx.att_dir, &q)
        })
        .unwrap();
    // Picked from the list read before someone else moved it to Done.
    f.ctx
        .store
        .write(|tx| task_ops::move_to(tx, &a, "done", "user", None, None, None))
        .unwrap();
    let picked = pick(backlog, &HashSet::new(), 5);
    assert_eq!(picked.len(), 1);
    let err = f.ctx.store.write(|tx| {
        task_ops::move_to(
            tx,
            &a,
            "approved",
            AUTOPILOT_ACTOR,
            None,
            None,
            Some("backlog"),
        )
    });
    assert!(err.is_err(), "expected_from guards the move");
    assert!(refill(&f.ctx, &[info("default", 0, true, 5)]).is_empty());
    assert_eq!(f.status(&a), "done");
}
