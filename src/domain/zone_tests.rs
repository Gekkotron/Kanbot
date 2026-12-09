use chrono::{LocalResult, NaiveDate, NaiveDateTime};

use super::*;
use crate::domain::time::parse_iso;

fn at(s: &str) -> DateTime<Utc> {
    parse_iso(s).unwrap()
}

fn local(s: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
}

fn paris() -> Zone {
    Zone::named("Europe/Paris").expect("the system tz database has Europe/Paris")
}

#[test]
fn utc_has_no_offset() {
    let utc = Zone::utc();
    assert_eq!(utc.name(), "UTC");
    assert_eq!(utc.offset_at(at("2026-07-01T00:00:00+00:00")), 0);
    assert_eq!(
        utc.from_local(local("2026-07-01 00:00")),
        LocalResult::Single(at("2026-07-01T00:00:00+00:00"))
    );
}

#[test]
fn named_zones_follow_their_rules() {
    let z = paris();
    assert_eq!(z.name(), "Europe/Paris");
    assert_eq!(z.offset_at(at("2026-12-08T12:00:00+00:00")), 3600);
    assert_eq!(z.offset_at(at("2026-07-01T12:00:00+00:00")), 7200);
    // Far past the last transition of the file: the POSIX rule of its footer.
    assert_eq!(z.offset_at(at("2080-07-01T12:00:00+00:00")), 7200);
    let tokyo = Zone::named("Asia/Tokyo").unwrap();
    assert_eq!(tokyo.offset_at(at("2026-07-01T12:00:00+00:00")), 9 * 3600);
}

#[test]
fn from_local_resolves_gaps_and_overlaps() {
    let z = paris();
    assert_eq!(
        z.from_local(local("2026-12-08 00:00")),
        LocalResult::Single(at("2026-12-07T23:00:00+00:00"))
    );
    // 2026-03-29 02:30 does not exist in Paris; 2026-10-25 02:30 happens twice.
    assert_eq!(z.from_local(local("2026-03-29 02:30")), LocalResult::None);
    assert_eq!(
        z.from_local(local("2026-10-25 02:30")),
        LocalResult::Ambiguous(
            at("2026-10-25T00:30:00+00:00"),
            at("2026-10-25T01:30:00+00:00")
        )
    );
    let day = NaiveDate::from_ymd_opt(2026, 3, 8).unwrap();
    let havana = Zone::named("America/Havana").unwrap();
    assert_eq!(
        havana.from_local(day.and_hms_opt(0, 0, 0).unwrap()),
        LocalResult::None
    );
}

#[test]
fn unknown_or_unsafe_names_are_refused() {
    for name in [
        "",
        "Mars/Olympus",
        "/etc/passwd",
        "../../etc/passwd",
        "Europe/../Europe/Paris",
        "Europe//Paris",
        "Europe/Paris/",
        "./Europe/Paris",
        "EST5EDT,M3.2.0,M11.1.0",
        "Europe/Paris\0",
        "zone.tab",
    ] {
        assert!(Zone::named(name).is_none(), "{name:?} should be refused");
    }
}

#[test]
fn zones_are_read_from_the_given_directories() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = std::fs::read(format!("{}/Europe/Paris", DIRECTORIES[0]))
        .or_else(|_| std::fs::read(format!("{}/Europe/Paris", DIRECTORIES[1])))
        .unwrap();
    std::fs::create_dir(dir.path().join("Test")).unwrap();
    std::fs::write(dir.path().join("Test/Zone"), bytes).unwrap();
    std::fs::write(dir.path().join("Junk"), b"not a tz file").unwrap();
    let dirs = [dir.path().to_str().unwrap().to_string()];
    let z = Zone::load("Test/Zone", &dirs).unwrap();
    assert_eq!(z.name(), "Test/Zone");
    assert_eq!(z.offset_at(at("2026-07-01T12:00:00+00:00")), 7200);
    assert!(Zone::load("Junk", &dirs).is_none());
    assert!(Zone::load("Test", &dirs).is_none());
    assert!(Zone::load("Europe/Paris", &dirs).is_none());
}
