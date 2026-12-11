//! `/api/stats` on a generated board with 50k history rows: the numbers are the ones the
//! generator implies, and loading plus computing stays fast.

use std::time::{Duration as StdDuration, Instant};

use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};

use super::{MERGED, MOVES, load};
use crate::domain::time::{format_iso, parse_iso};
use crate::domain::zone::Zone;
use crate::stats::compute;
use crate::store::Store;
use crate::store::testutil::temp_store;

const CARDS: usize = 2000;
const COMMENTS: usize = 20;
const PROJECTS: [&str; 4] = ["default", "p1", "p2", "p3"];
/// Load and compute take about 50 ms in a debug build; the rest is room for a slow CI
/// runner.
const BUDGET: StdDuration = StdDuration::from_secs(3);

fn base() -> DateTime<Utc> {
    parse_iso("2026-10-01T00:00:00+00:00").unwrap()
}

fn now() -> DateTime<Utc> {
    parse_iso("2026-12-08T12:00:00+00:00").unwrap()
}

/// Card `i`: in project `i % 4`; moved to analyst, in progress, testing; to done unless
/// `i % 3 == 0`; a PR link when `i % 2 == 0`; a `✅ merged` comment when it has a PR, is
/// done and `i % 4 == 0`; one worker of 58 minutes (no recorded end when `i % 10 == 0`: it
/// is then taken to stop at the move to testing, 58 minutes later too).
fn generate(store: &Store) -> usize {
    store
        .write(|tx| {
            for p in &PROJECTS[1..] {
                tx.execute(
                    "INSERT INTO projects (id, name, color, icon, sort_order, created_at) \
                     VALUES (?1, ?1, '#fff', '', 1, '2026-01-01T00:00:00+00:00')",
                    [p],
                )?;
            }
            let mut card = tx.prepare(
                "INSERT INTO tasks (id, title, status, created_at, moved_at, project_id) \
                 VALUES (?1, ?1, ?2, ?3, ?4, ?5)",
            )?;
            let mut hist = tx.prepare(
                "INSERT INTO task_history (task_id, ts, actor, action, from_status, \
                 to_status, comment) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            let mut link =
                tx.prepare("INSERT INTO task_links (task_id, type, value) VALUES (?1, 'pr', ?2)")?;
            let mut worker = tx.prepare(
                "INSERT INTO workers (task_id, project_id, state, started, ended) \
                 VALUES (?1, ?2, 'done', ?3, ?4)",
            )?;
            let filler = "progress note: ran the tests, read the code, wrote a plan. ".repeat(4);
            let mut rows = 0;
            for i in 0..CARDS {
                let id = format!("T-{i:05}");
                let pid = PROJECTS[i % 4];
                let t0 = base() + Duration::minutes(30 * i as i64);
                let ts = |m: i64| format_iso(t0 + Duration::minutes(m));
                let done = i % 3 != 0;
                let last = if done { ts(120) } else { ts(60) };
                let status = if done { "done" } else { "testing" };
                card.execute(rusqlite::params![id, status, ts(0), last, pid])?;
                let mut h = |m: i64,
                             actor: &str,
                             action: &str,
                             from: Option<&str>,
                             to: Option<&str>,
                             c: Option<&str>| {
                    rows += 1;
                    hist.execute(rusqlite::params![id, ts(m), actor, action, from, to, c])
                };
                h(0, "user", "create", None, None, None)?;
                h(1, "user", "move", Some("backlog"), Some("analyst"), None)?;
                h(
                    2,
                    "claude",
                    "move",
                    Some("analyst"),
                    Some("in_progress"),
                    None,
                )?;
                for c in 0..COMMENTS {
                    h(3 + c as i64, "claude", "comment", None, None, Some(&filler))?;
                }
                h(40, "user", "update", None, None, Some("size: M → L"))?;
                h(
                    60,
                    "claude",
                    "move",
                    Some("in_progress"),
                    Some("testing"),
                    None,
                )?;
                if done {
                    h(
                        120,
                        "agent:review",
                        "move",
                        Some("testing"),
                        Some("done"),
                        None,
                    )?;
                }
                if i % 2 == 0 {
                    link.execute(rusqlite::params![
                        id,
                        format!("https://example.com/pull/{i}")
                    ])?;
                    if done && i % 4 == 0 {
                        h(
                            119,
                            "agent:review",
                            "comment",
                            None,
                            None,
                            Some("✅ merged #1 (squash)"),
                        )?;
                    }
                }
                let ended = (i % 10 != 0).then(|| ts(60));
                worker.execute(rusqlite::params![id, pid, ts(2), ended])?;
            }
            Ok(rows)
        })
        .unwrap()
}

/// The totals the generator implies for the cards `pick` keeps.
fn expected(pick: impl Fn(usize) -> bool) -> Value {
    let cards: Vec<usize> = (0..CARDS).filter(|i| pick(*i)).collect();
    let n = |f: &dyn Fn(usize) -> bool| cards.iter().filter(|i| f(**i)).count();
    let done = n(&|i| i % 3 != 0);
    let merged_exact = n(&|i| i % 4 == 0 && i % 3 != 0);
    let merged = n(&|i| i % 2 == 0 && i % 3 != 0);
    let unended = n(&|i| i % 10 == 0);
    let hours = ((cards.len() * 58) as f64 / 60.0 * 10.0).round() / 10.0;
    json!({
        "cards_done": [done, true],
        "workers_started": [cards.len(), true],
        "agent_hours": [hours, unended == 0],
        "prs_opened": [n(&|i| i % 2 == 0), n(&|i| i % 2 == 0) == 0],
        "prs_merged": [merged, merged == merged_exact],
    })
}

fn summary(totals: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for (k, m) in totals.as_object().unwrap() {
        out.insert(k.clone(), json!([m["value"], m["exact"]]));
    }
    Value::Object(out)
}

#[test]
fn fifty_thousand_history_rows_give_the_generated_numbers_quickly() {
    let (_d, store) = temp_store();
    let rows = generate(&store);
    assert!(rows >= 50_000, "{rows} history rows");
    let projects: Vec<(String, String)> = PROJECTS
        .iter()
        .map(|p| (p.to_string(), p.to_string()))
        .collect();

    let started = Instant::now();
    let (r, slots) = store.read(load).unwrap();
    let body = compute(&r, &slots, &projects, now(), &Zone::utc(), None);
    let took = started.elapsed();

    assert_eq!(summary(&body["totals"]["all"]), expected(|_| true));
    for (k, p) in PROJECTS.iter().enumerate() {
        let row = body["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == *p)
            .unwrap();
        assert_eq!(
            summary(&row["totals"]["all"]),
            expected(|i| i % 4 == k),
            "{p}"
        );
        let only = compute(&r, &slots, &projects, now(), &Zone::utc(), Some(p));
        assert_eq!(only["totals"], row["totals"], "{p}");
    }
    // The generated cards all finished before the last week.
    assert_eq!(body["totals"]["7d"]["cards_done"]["value"], 0);
    assert_eq!(body["running"], 0);
    assert!(took < BUDGET, "load + compute took {took:?}");
}

fn plan(store: &Store, sql: &str) -> Vec<String> {
    store
        .read(|c| {
            let mut st = c.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
            let rows = st.query_map([], |r| r.get::<_, String>(3))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .unwrap()
}

#[test]
fn history_is_read_through_its_indexes_not_scanned() {
    let (_d, store) = temp_store();
    let moves = plan(&store, MOVES);
    assert!(
        moves
            .iter()
            .any(|d| d.contains("USING INDEX idx_history_action")),
        "{moves:?}"
    );
    let merged = plan(&store, MERGED);
    assert!(
        merged
            .iter()
            .any(|d| d.contains("USING INDEX idx_history_merged")),
        "{merged:?}"
    );
    for d in moves.iter().chain(&merged) {
        assert_ne!(d, "SCAN h", "a full scan of task_history");
    }
}
