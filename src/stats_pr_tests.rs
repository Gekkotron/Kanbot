//! Pull requests opened and merged in the statistics.

use super::tests::{all, at, mv, run};
use super::*;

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
