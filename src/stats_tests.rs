use super::*;

fn at(s: &str) -> DateTime<Utc> {
    parse_iso(s).unwrap()
}

fn mv(task: &str, project: &str, ts: &str, to: &str) -> Move {
    Move {
        task_id: task.into(),
        project_id: project.into(),
        ts: ts.into(),
        to_status: to.into(),
    }
}

fn slot(project: &str, task: &str, running: bool, started: &str, ended: Option<&str>) -> Slot {
    Slot {
        project_id: project.into(),
        task_id: task.into(),
        running,
        started: started.into(),
        ended: ended.map(String::from),
    }
}

const NOW: &str = "2026-12-08T12:00:00+00:00";

fn projects() -> Vec<(String, String)> {
    vec![("p".into(), "P".into()), ("q".into(), "Q".into())]
}

fn run(rows: &Rows, slots: &[Slot], project: Option<&str>) -> Value {
    compute(rows, slots, &projects(), at(NOW), &Zone::utc(), project)
}

fn all(v: &Value, period: &str, key: &str) -> Value {
    v["totals"][period][key].clone()
}

#[test]
fn the_response_has_its_keys_in_order_and_the_fixed_labels() {
    let v = run(&Rows::default(), &[], None);
    let keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        [
            "generated_at",
            "tz",
            "project",
            "periods",
            "metrics",
            "totals",
            "projects",
            "daily",
            "running"
        ]
    );
    assert_eq!(v["generated_at"], NOW);
    assert_eq!(v["tz"], "UTC");
    assert_eq!(v["project"], Value::Null);
    assert_eq!(v["periods"], json!(["today", "7d", "30d", "all"]));
    assert_eq!(
        v["metrics"],
        json!([
            {"key": "cards_done", "label": "Cards finished", "unit": "count"},
            {"key": "workers_started", "label": "Workers started", "unit": "count"},
            {"key": "agent_hours", "label": "Agent hours", "unit": "hours"},
            {"key": "prs_opened", "label": "PRs opened", "unit": "count"},
            {"key": "prs_merged", "label": "PRs merged", "unit": "count"},
        ])
    );
    let m = &v["totals"]["all"]["cards_done"];
    assert_eq!(
        m,
        &json!({"value": 0, "exact": true, "note": "Cards moved to Done, each card counted once."})
    );
    assert_eq!(v["totals"]["all"]["agent_hours"]["value"], json!(0.0));
    assert_eq!(v["running"], 0);
    assert_eq!(v["daily"].as_array().unwrap().len(), 30);
    assert_eq!(v["daily"][29]["date"], "2026-12-08");
    assert_eq!(v["daily"][0]["date"], "2026-11-09");
    let day_keys: Vec<_> = v["daily"][0].as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        day_keys,
        [
            "date",
            "cards_done",
            "workers_started",
            "agent_hours",
            "prs_opened",
            "prs_merged"
        ]
    );
}

#[test]
fn cards_done_counts_each_card_once_and_is_exact() {
    let rows = Rows {
        moves: vec![
            mv("a", "p", "2026-12-08T01:00:00+00:00", "done"),
            mv("a", "p", "2026-12-08T02:00:00+00:00", "testing"),
            mv("a", "p", "2026-12-08T03:00:00+00:00", "done"),
            mv("b", "p", "2026-12-01T03:00:00+00:00", "done"),
            mv("c", "p", "2026-10-01T03:00:00+00:00", "done"),
            mv("d", "p", "2026-12-08T03:00:00+00:00", "blocked"),
        ],
        ..Rows::default()
    };
    let v = run(&rows, &[], None);
    assert_eq!(all(&v, "today", "cards_done")["value"], 1);
    assert_eq!(all(&v, "7d", "cards_done")["value"], 1);
    assert_eq!(all(&v, "30d", "cards_done")["value"], 2);
    assert_eq!(all(&v, "all", "cards_done")["value"], 3);
    assert_eq!(all(&v, "all", "cards_done")["exact"], true);
    assert_eq!(v["daily"][29]["cards_done"], 1);
    assert_eq!(v["daily"][22]["cards_done"], 1);
}

#[test]
fn a_project_filter_and_the_per_project_table() {
    let rows = Rows {
        moves: vec![
            mv("a", "p", "2026-12-08T01:00:00+00:00", "done"),
            mv("b", "q", "2026-12-08T01:00:00+00:00", "done"),
            mv("c", "q", "2026-12-07T01:00:00+00:00", "done"),
        ],
        ..Rows::default()
    };
    let v = run(&rows, &[], None);
    assert_eq!(all(&v, "all", "cards_done")["value"], 3);
    let table = v["projects"].as_array().unwrap();
    assert_eq!(table.len(), 2);
    assert_eq!(table[0]["id"], "p");
    assert_eq!(table[0]["name"], "P");
    assert_eq!(table[0]["totals"]["all"]["cards_done"]["value"], 1);
    assert_eq!(table[1]["totals"]["today"]["cards_done"]["value"], 1);
    assert_eq!(table[1]["totals"]["all"]["cards_done"]["value"], 2);
    let only = run(&rows, &[], Some("q"));
    assert_eq!(only["project"], "q");
    assert_eq!(all(&only, "all", "cards_done")["value"], 2);
    assert_eq!(only["projects"], json!([]));
}

#[test]
fn worker_hours_use_the_recorded_end_exactly() {
    let slots = [slot(
        "p",
        "a",
        false,
        "2026-12-08T08:00:00+00:00",
        Some("2026-12-08T10:30:00+00:00"),
    )];
    let v = run(&Rows::default(), &slots, None);
    let h = all(&v, "all", "agent_hours");
    assert_eq!(h["value"], json!(2.5));
    assert_eq!(h["exact"], true);
    assert_eq!(h["note"], "Worker time from slot start to release.");
    assert_eq!(all(&v, "all", "workers_started")["value"], 1);
    assert_eq!(v["running"], 0);
    assert_eq!(v["daily"][29]["agent_hours"], json!(2.5));
}

#[test]
fn hours_are_split_across_range_edges() {
    // 22:00 to 02:00 over midnight: two hours today, two yesterday.
    let slots = [slot(
        "p",
        "a",
        false,
        "2026-12-07T22:00:00+00:00",
        Some("2026-12-08T02:00:00+00:00"),
    )];
    let v = run(&Rows::default(), &slots, None);
    assert_eq!(all(&v, "today", "agent_hours")["value"], json!(2.0));
    assert_eq!(all(&v, "all", "agent_hours")["value"], json!(4.0));
    assert_eq!(v["daily"][28]["agent_hours"], json!(2.0));
    assert_eq!(v["daily"][29]["agent_hours"], json!(2.0));
}

#[test]
fn a_running_worker_runs_until_now_and_is_counted_as_running() {
    let slots = [slot("p", "a", true, "2026-12-08T10:00:00+00:00", None)];
    let rows = Rows {
        moves: vec![mv("a", "p", "2026-12-08T10:00:00+00:00", "in_progress")],
        ..Rows::default()
    };
    let v = run(&rows, &slots, None);
    assert_eq!(v["running"], 1);
    assert_eq!(all(&v, "all", "agent_hours")["value"], json!(2.0));
    assert_eq!(all(&v, "all", "agent_hours")["exact"], true);
}

#[test]
fn a_running_worker_on_a_finished_card_is_not_running() {
    let started = "2026-12-08T10:00:00+00:00";
    for (status, pr, finished) in [
        ("done", false, true),
        ("uat", false, true),
        ("blocked", false, true),
        ("cancelled", false, true),
        ("testing", true, true),
        ("testing", false, false),
        ("in_progress", true, false),
    ] {
        let mut rows = Rows {
            moves: vec![mv("a", "p", "2026-12-08T11:00:00+00:00", status)],
            ..Rows::default()
        };
        if pr {
            rows.pr_cards.insert("a".into());
        }
        let v = run(&rows, &[slot("p", "a", true, started, None)], None);
        assert_eq!(v["running"], i64::from(!finished), "{status} pr={pr}");
        if finished {
            // The end is the card's next finishing move: an estimate of one hour.
            let h = all(&v, "all", "agent_hours");
            assert_eq!(h["value"], json!(1.0));
            assert_eq!(h["exact"], false, "{status}");
        }
    }
}

#[test]
fn an_unknown_end_is_the_next_finishing_move_or_the_card_time_or_nothing() {
    let started = "2026-12-08T08:00:00+00:00";
    // Next move into a finishing column after the start (an earlier move is ignored).
    let rows = Rows {
        moves: vec![
            mv("a", "p", "2026-12-08T07:00:00+00:00", "done"),
            mv("a", "p", "2026-12-08T08:30:00+00:00", "in_progress"),
            mv("a", "p", "2026-12-08T09:00:00+00:00", "blocked"),
        ],
        ..Rows::default()
    };
    let v = run(&rows, &[slot("p", "a", false, started, None)], None);
    let h = all(&v, "all", "agent_hours");
    assert_eq!(h["value"], json!(1.0));
    assert_eq!(h["exact"], false);
    assert!(
        h["note"]
            .as_str()
            .unwrap()
            .starts_with("Some workers have no recorded end")
    );
    // No such move: the card's last status change.
    let rows = Rows {
        moved_at: [("a".to_string(), "2026-12-08T09:30:00+00:00".to_string())].into(),
        ..Rows::default()
    };
    let v = run(&rows, &[slot("p", "a", false, started, None)], None);
    assert_eq!(all(&v, "all", "agent_hours")["value"], json!(1.5));
    // Card time not after the start: zero length, still inexact, in the range it started.
    let rows = Rows {
        moved_at: [("a".to_string(), "2026-12-08T07:00:00+00:00".to_string())].into(),
        ..Rows::default()
    };
    let v = run(&rows, &[slot("p", "a", false, started, None)], None);
    let h = all(&v, "today", "agent_hours");
    assert_eq!(
        (h["value"].clone(), h["exact"].clone()),
        (json!(0.0), json!(false))
    );
    let h = all(&v, "7d", "agent_hours");
    assert_eq!(h["exact"], false);
    // Out of range: the unknown end does not taint it.
    let v = compute(
        &rows,
        &[slot("p", "a", false, started, None)],
        &[],
        at("2026-12-20T12:00:00+00:00"),
        &Zone::utc(),
        None,
    );
    assert_eq!(all(&v, "today", "agent_hours")["exact"], true);
    assert_eq!(all(&v, "all", "agent_hours")["exact"], false);
}

#[test]
fn restarted_cards_count_once_per_worker_row() {
    let slots = [
        slot(
            "p",
            "a",
            false,
            "2026-12-08T01:00:00+00:00",
            Some("2026-12-08T02:00:00+00:00"),
        ),
        slot(
            "p",
            "a",
            false,
            "2026-12-08T03:00:00+00:00",
            Some("2026-12-08T04:00:00+00:00"),
        ),
        slot(
            "p",
            "a",
            false,
            "garbage",
            Some("2026-12-08T04:00:00+00:00"),
        ),
    ];
    let v = run(&Rows::default(), &slots, None);
    assert_eq!(all(&v, "all", "workers_started")["value"], 2);
    assert_eq!(all(&v, "all", "agent_hours")["value"], json!(2.0));
}

#[test]
fn workers_of_other_projects_are_filtered_out() {
    let slots = [
        slot(
            "p",
            "a",
            false,
            "2026-12-08T01:00:00+00:00",
            Some("2026-12-08T02:00:00+00:00"),
        ),
        slot(
            "q",
            "b",
            false,
            "2026-12-08T01:00:00+00:00",
            Some("2026-12-08T03:00:00+00:00"),
        ),
    ];
    let v = run(&Rows::default(), &slots, Some("p"));
    assert_eq!(all(&v, "all", "workers_started")["value"], 1);
    assert_eq!(all(&v, "all", "agent_hours")["value"], json!(1.0));
}

#[test]
fn prs_opened_is_dated_by_the_first_testing_move_and_is_an_estimate() {
    let mut rows = Rows {
        moves: vec![
            mv("a", "p", "2026-12-08T05:00:00+00:00", "testing"),
            mv("a", "p", "2026-12-08T06:00:00+00:00", "in_progress"),
            mv("a", "p", "2026-12-08T07:00:00+00:00", "testing"),
            mv("b", "p", "2026-12-08T05:00:00+00:00", "testing"),
        ],
        ..Rows::default()
    };
    rows.pr_cards.insert("a".into());
    let v = run(&rows, &[], None);
    let m = all(&v, "all", "prs_opened");
    assert_eq!(m["value"], 1);
    assert_eq!(m["exact"], false);
    // An empty range stays exact.
    assert_eq!(
        all(&run(&rows, &[], None), "today", "prs_opened")["value"],
        1
    );
    let v = compute(
        &rows,
        &[],
        &[],
        at("2026-12-20T12:00:00+00:00"),
        &Zone::utc(),
        None,
    );
    assert_eq!(
        all(&v, "today", "prs_opened"),
        json!({
            "value": 0, "exact": true,
            "note": "Cards with a PR link, dated by their first move to Testing (links carry no date)."
        })
    );
}

#[test]
fn prs_merged_uses_the_comment_and_falls_back_to_done_inexactly() {
    let mut rows = Rows {
        moves: vec![
            mv("a", "p", "2026-12-08T05:00:00+00:00", "done"),
            mv("b", "p", "2026-12-08T05:30:00+00:00", "done"),
            mv("b", "p", "2026-12-08T06:30:00+00:00", "done"),
        ],
        merged: vec![
            Merged {
                task_id: "a".into(),
                project_id: "p".into(),
                ts: "2026-12-08T04:00:00+00:00".into(),
            },
            Merged {
                task_id: "a".into(),
                project_id: "p".into(),
                ts: "2026-12-01T04:00:00+00:00".into(),
            },
        ],
        ..Rows::default()
    };
    rows.pr_cards
        .extend(["a".to_string(), "b".to_string(), "c".to_string()]);
    let v = run(&rows, &[], None);
    // a: the first comment, exact; b: its first done, inexact; c: never done.
    let m = all(&v, "today", "prs_merged");
    assert_eq!(m["value"], 2);
    assert_eq!(m["exact"], false);
    assert!(
        m["note"]
            .as_str()
            .unwrap()
            .starts_with("Includes cards with a PR")
    );
    let only_a = Rows {
        moves: vec![],
        merged: rows.merged.clone(),
        pr_cards: rows.pr_cards.clone(),
        ..Rows::default()
    };
    let m = all(&run(&only_a, &[], None), "all", "prs_merged");
    assert_eq!(
        (m["value"].clone(), m["exact"].clone()),
        (json!(1), json!(true))
    );
    // A merged comment on a card without a PR link still counts.
    let no_pr = Rows {
        merged: rows.merged.clone(),
        ..Rows::default()
    };
    assert_eq!(
        all(&run(&no_pr, &[], None), "all", "prs_merged")["value"],
        1
    );
}

#[test]
fn unparseable_times_are_skipped() {
    let rows = Rows {
        moves: vec![mv("a", "p", "nope", "done")],
        ..Rows::default()
    };
    assert_eq!(all(&run(&rows, &[], None), "all", "cards_done")["value"], 0);
}
