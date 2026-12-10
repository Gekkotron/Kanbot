//! The statistics page: totals per period from what the board already keeps
//! (docs/BEHAVIOR.md, A.3.3). Pure: it takes the facts read from the store and the clock,
//! and never calls `gh` or `se`.
//!
//! What is exact and what is an estimate: a card's move to Done is exact; the time a PR
//! was opened is not recorded, so it is dated by the card's first move to Testing; a worker
//! without a recorded end is taken to stop at the card's next move out of work.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, LocalResult, NaiveDate, Utc};
use serde_json::{Map, Value, json};

use crate::domain::time::{format_iso, parse_iso};
use crate::domain::zone::Zone;

pub const METRICS: [&str; 5] = [
    "cards_done",
    "workers_started",
    "agent_hours",
    "prs_opened",
    "prs_merged",
];
pub const PERIODS: [&str; 4] = ["today", "7d", "30d", "all"];
/// Days in the daily series.
pub const DAYS: i64 = 30;

/// (label, unit)
fn label(key: &str) -> (&'static str, &'static str) {
    match key {
        "cards_done" => ("Cards finished", "count"),
        "workers_started" => ("Workers started", "count"),
        "agent_hours" => ("Agent hours", "hours"),
        "prs_opened" => ("PRs opened", "count"),
        _ => ("PRs merged", "count"),
    }
}

/// The note of a metric: its text when every contributing time is exact, else the estimate's.
fn note(key: &str, exact: bool) -> &'static str {
    let (when_exact, when_estimate) = match key {
        "cards_done" => (
            "Cards moved to Done, each card counted once.",
            "Cards moved to Done, each card counted once.",
        ),
        "workers_started" => (
            "Workers started by the autopilot (worker records are kept since 2026-12-07).",
            "Workers started by the autopilot (worker records are kept since 2026-12-07).",
        ),
        "agent_hours" => (
            "Worker time from slot start to release.",
            "Some workers have no recorded end: it is taken as the card's next move to \
             Testing, Blocked or Done.",
        ),
        "prs_opened" => (
            "Cards with a PR link, dated by their first move to Testing (links carry no date).",
            "Cards with a PR link, dated by their first move to Testing (links carry no date).",
        ),
        _ => (
            "PRs merged by the board's review.",
            "Includes cards with a PR that reached Done without the board's review: merged by \
             hand, or possibly closed.",
        ),
    };
    if exact { when_exact } else { when_estimate }
}

/// A worker that stopped at the card's next move into one of these.
const FINISH: [&str; 5] = ["testing", "uat", "done", "blocked", "cancelled"];
/// Columns where a worker still marked running is over (testing only with a PR link): the
/// sync releases it within a minute.
const OVER: [&str; 4] = ["uat", "done", "blocked", "cancelled"];

/// One history `move`, oldest first.
#[derive(Debug, Clone)]
pub struct Move {
    pub task_id: String,
    pub project_id: String,
    pub ts: String,
    pub to_status: String,
}

/// A `✅ merged #N` comment.
#[derive(Debug, Clone)]
pub struct Merged {
    pub task_id: String,
    pub project_id: String,
    pub ts: String,
}

/// The facts read from history and cards.
#[derive(Debug, Clone, Default)]
pub struct Rows {
    pub moves: Vec<Move>,
    pub merged: Vec<Merged>,
    /// Cards with a PR link.
    pub pr_cards: HashSet<String>,
    /// Card -> time of its last status change.
    pub moved_at: HashMap<String, String>,
}

/// One worker row, already matched to a card of its own project.
#[derive(Debug, Clone)]
pub struct Slot {
    pub project_id: String,
    pub task_id: String,
    pub running: bool,
    pub started: String,
    pub ended: Option<String>,
}

/// The IANA zone named by `tz`; UTC when absent or unknown.
pub fn parse_tz(tz: Option<&str>) -> Zone {
    tz.map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(Zone::named)
        .unwrap_or_else(Zone::utc)
}

/// key -> times, each with whether it is exact: a key counts once in a range when any of
/// its times falls in it.
type Events = HashMap<String, Vec<(DateTime<Utc>, bool)>>;

#[derive(Default)]
struct Facts {
    cards_done: Events,
    workers: Events,
    opened: Events,
    merged: Events,
    intervals: Vec<(DateTime<Utc>, DateTime<Utc>, bool)>,
    running: i64,
}

fn card_finished(
    tid: &str,
    moves: &HashMap<String, Vec<(DateTime<Utc>, String)>>,
    rows: &Rows,
) -> bool {
    let Some(last) = moves.get(tid).and_then(|m| m.last()) else {
        return false;
    };
    OVER.contains(&last.1.as_str()) || (last.1 == "testing" && rows.pr_cards.contains(tid))
}

fn facts(rows: &Rows, slots: &[Slot], only: Option<&str>, now: DateTime<Utc>) -> Facts {
    let keep = |pid: &str| only.is_none_or(|p| p == pid);
    let mut f = Facts::default();
    let mut first_testing: HashMap<&str, DateTime<Utc>> = HashMap::new();
    let mut moves: HashMap<String, Vec<(DateTime<Utc>, String)>> = HashMap::new();
    for m in &rows.moves {
        let Some(t) = parse_iso(&m.ts).filter(|_| keep(&m.project_id)) else {
            continue;
        };
        moves
            .entry(m.task_id.clone())
            .or_default()
            .push((t, m.to_status.clone()));
        match m.to_status.as_str() {
            "done" => f
                .cards_done
                .entry(m.task_id.clone())
                .or_default()
                .push((t, true)),
            "testing" => {
                first_testing.entry(&m.task_id).or_insert(t);
            }
            _ => {}
        }
    }
    for (tid, t) in first_testing {
        if rows.pr_cards.contains(tid) {
            f.opened.insert(tid.to_string(), vec![(t, false)]);
        }
    }
    for m in &rows.merged {
        if let Some(t) = parse_iso(&m.ts).filter(|_| keep(&m.project_id)) {
            f.merged
                .entry(m.task_id.clone())
                .or_insert_with(|| vec![(t, true)]);
        }
    }
    for tid in &rows.pr_cards {
        if let (false, Some(done)) = (f.merged.contains_key(tid), f.cards_done.get(tid)) {
            let first = done[0].0;
            f.merged.insert(tid.clone(), vec![(first, false)]);
        }
    }
    for (i, s) in slots.iter().enumerate() {
        let Some(start) = parse_iso(&s.started).filter(|_| keep(&s.project_id)) else {
            continue;
        };
        f.workers.insert(i.to_string(), vec![(start, true)]);
        if s.running && !card_finished(&s.task_id, &moves, rows) {
            f.running += 1;
            f.intervals.push((start, start.max(now), true));
            continue;
        }
        if let Some(end) = s.ended.as_deref().and_then(parse_iso) {
            f.intervals.push((start, start.max(end), true));
            continue;
        }
        let next = moves
            .get(&s.task_id)
            .into_iter()
            .flatten()
            .find(|(t, st)| *t > start && FINISH.contains(&st.as_str()))
            .map(|(t, _)| *t);
        let end = next.unwrap_or_else(|| {
            // No known end: a zero-length, inexact interval.
            let last = rows.moved_at.get(&s.task_id).and_then(|v| parse_iso(v));
            last.filter(|l| *l > start).unwrap_or(start)
        });
        f.intervals.push((start, end, false));
    }
    f
}

fn within(t: DateTime<Utc>, lo: Option<DateTime<Utc>>, hi: Option<DateTime<Utc>>) -> bool {
    lo.is_none_or(|l| t >= l) && hi.is_none_or(|h| t < h)
}

fn metric(key: &str, value: Value, exact: bool) -> Value {
    json!({"value": value, "exact": exact, "note": note(key, exact)})
}

fn count(events: &Events, lo: Option<DateTime<Utc>>, hi: Option<DateTime<Utc>>) -> (i64, bool) {
    let (mut n, mut exact) = (0, true);
    for times in events.values() {
        let hits: Vec<bool> = times
            .iter()
            .filter(|(t, _)| within(*t, lo, hi))
            .map(|(_, ex)| *ex)
            .collect();
        if !hits.is_empty() {
            n += 1;
            exact &= hits.iter().all(|e| *e);
        }
    }
    (n, exact)
}

/// The five metrics (in [`METRICS`] order) over the range `lo <= t < hi`.
fn totals(f: &Facts, lo: Option<DateTime<Utc>>, hi: Option<DateTime<Utc>>) -> Map<String, Value> {
    let mut seconds = 0.0;
    let mut hours_exact = true;
    for (a, b, ex) in &f.intervals {
        let a2 = lo.map_or(*a, |l| (*a).max(l));
        let b2 = hi.map_or(*b, |h| (*b).min(h));
        if b2 > a2 {
            seconds += (b2 - a2).num_milliseconds() as f64 / 1000.0;
            hours_exact &= ex;
        } else if !ex && within(*a, lo, hi) {
            // A worker whose end is unknown started in this range.
            hours_exact = false;
        }
    }
    let hours = (seconds / 3600.0 * 10.0).round() / 10.0;
    let mut out = Map::new();
    for key in METRICS {
        let m = match key {
            "agent_hours" => metric(key, json!(hours), hours_exact),
            _ => {
                let events = match key {
                    "cards_done" => &f.cards_done,
                    "workers_started" => &f.workers,
                    "prs_opened" => &f.opened,
                    _ => &f.merged,
                };
                let (n, exact) = count(events, lo, hi);
                metric(key, json!(n), exact)
            }
        };
        out.insert(key.to_string(), m);
    }
    out
}

/// Midnight of `day` in `tz`, as a UTC instant. An ambiguous midnight is the first one; a
/// midnight skipped by a clock change takes the offset in force before it.
fn local_midnight(day: NaiveDate, tz: &Zone) -> DateTime<Utc> {
    let naive = day.and_hms_opt(0, 0, 0).unwrap_or_default();
    match tz.from_local(naive) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => t,
        LocalResult::None => {
            let before = naive - Duration::hours(1);
            let offset = tz
                .from_local(before)
                .earliest()
                .map_or(0, |t| tz.offset_at(t));
            (naive - Duration::seconds(i64::from(offset))).and_utc()
        }
    }
}

type Bounds = (Option<DateTime<Utc>>, Option<DateTime<Utc>>);

/// The `/api/stats` body. `projects` is `(id, name)` of the projects for the per-project
/// table, which is left empty when `project_id` filters.
pub fn compute(
    rows: &Rows,
    slots: &[Slot],
    projects: &[(String, String)],
    now: DateTime<Utc>,
    tz: &Zone,
    project_id: Option<&str>,
) -> Value {
    let today = (now + Duration::seconds(i64::from(tz.offset_at(now)))).date_naive();
    let bounds = |period: &str| -> Bounds {
        match period {
            "today" => (Some(local_midnight(today, tz)), None),
            "7d" => (Some(now - Duration::days(7)), None),
            "30d" => (Some(now - Duration::days(30)), None),
            _ => (None, None),
        }
    };
    let all = facts(rows, slots, project_id, now);
    let by_period = |f: &Facts| -> Map<String, Value> {
        PERIODS
            .iter()
            .map(|p| {
                let (lo, hi) = bounds(p);
                (p.to_string(), Value::Object(totals(f, lo, hi)))
            })
            .collect()
    };
    let daily: Vec<Value> = (0..DAYS)
        .rev()
        .map(|back| {
            let day = today - Duration::days(back);
            let lo = local_midnight(day, tz);
            let hi = local_midnight(day + Duration::days(1), tz);
            let t = totals(&all, Some(lo), Some(hi));
            let mut row = Map::new();
            row.insert("date".into(), json!(day.format("%Y-%m-%d").to_string()));
            for key in METRICS {
                row.insert(key.into(), t[key]["value"].clone());
            }
            Value::Object(row)
        })
        .collect();
    let per_project: Vec<Value> = if project_id.is_some() {
        Vec::new()
    } else {
        projects
            .iter()
            .map(|(id, name)| {
                let pf = facts(rows, slots, Some(id), now);
                json!({"id": id, "name": name, "totals": by_period(&pf)})
            })
            .collect()
    };
    json!({
        "generated_at": format_iso(now),
        "tz": tz.name(),
        "project": project_id,
        "periods": PERIODS,
        "metrics": METRICS.iter().map(|k| {
            let (l, u) = label(k);
            json!({"key": k, "label": l, "unit": u})
        }).collect::<Vec<_>>(),
        "totals": by_period(&all),
        "projects": per_project,
        "daily": daily,
        "running": all.running,
    })
}

#[cfg(test)]
#[path = "stats_pr_tests.rs"]
mod pr_tests;
#[cfg(test)]
#[path = "stats_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "stats_tz_tests.rs"]
mod tz_tests;
