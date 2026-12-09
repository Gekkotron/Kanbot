//! Time zones in the statistics.

use super::*;

const NOW: &str = "2026-12-08T12:00:00+00:00";

fn at(s: &str) -> DateTime<Utc> {
    parse_iso(s).unwrap()
}

fn one_done(ts: &str) -> Rows {
    Rows {
        moves: vec![Move {
            task_id: "a".into(),
            project_id: "p".into(),
            ts: ts.into(),
            to_status: "done".into(),
        }],
        ..Rows::default()
    }
}

fn stats(rows: &Rows, now: &str, tz: &Zone) -> Value {
    compute(rows, &[], &[], at(now), tz, None)
}

fn today_done(v: &Value) -> Value {
    v["totals"]["today"]["cards_done"]["value"].clone()
}

#[test]
fn today_follows_the_time_zone() {
    let rows = one_done("2026-12-07T23:30:00+00:00");
    // 12:00 UTC on the 8th is 13:00 in Paris: the done move was at 00:30 on the 8th.
    let v = stats(&rows, NOW, &parse_tz(Some("Europe/Paris")));
    assert_eq!(v["tz"], "Europe/Paris");
    assert_eq!(today_done(&v), 1);
    assert_eq!(v["daily"][29]["date"], "2026-12-08");
    assert_eq!(v["daily"][29]["cards_done"], 1);
    let v = stats(&rows, NOW, &Zone::utc());
    assert_eq!(today_done(&v), 0);
    assert_eq!(v["daily"][28]["cards_done"], 1);
    // New York is on the 8th too (07:00) but its day began at 05:00 UTC.
    let v = stats(&rows, NOW, &parse_tz(Some("America/New_York")));
    assert_eq!(today_done(&v), 0);
}

#[test]
fn bad_zones_fall_back_to_utc() {
    assert_eq!(parse_tz(None).name(), "UTC");
    assert_eq!(parse_tz(Some("")).name(), "UTC");
    assert_eq!(parse_tz(Some("Mars/Olympus")).name(), "UTC");
    assert_eq!(parse_tz(Some(" Asia/Tokyo ")).name(), "Asia/Tokyo");
}

#[test]
fn local_midnight_handles_clock_changes() {
    let paris = parse_tz(Some("Europe/Paris"));
    let day = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
    // Winter (UTC+1) and summer (UTC+2).
    assert_eq!(
        local_midnight(day("2026-12-08"), &paris),
        at("2026-12-07T23:00:00+00:00")
    );
    assert_eq!(
        local_midnight(day("2026-07-01"), &paris),
        at("2026-06-30T22:00:00+00:00")
    );
    // Havana skips midnight when the clocks go forward (2026-03-08): the offset before it.
    let havana = parse_tz(Some("America/Havana"));
    assert_eq!(
        local_midnight(day("2026-03-08"), &havana),
        at("2026-03-08T05:00:00+00:00")
    );
    // The daily series still has 30 distinct days across a change.
    let v = stats(&Rows::default(), "2026-03-20T12:00:00+00:00", &havana);
    let dates: HashSet<_> = v["daily"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["date"].to_string())
        .collect();
    assert_eq!(dates.len(), 30);
}
