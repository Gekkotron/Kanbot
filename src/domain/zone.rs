//! IANA time zones, read from the system's tz database (`$TZDIR`, else
//! `/usr/share/zoneinfo`) when they are asked for.
//!
//! Nothing is compiled in: a built-in database (chrono-tz) is about 66 000 static spans,
//! each with a pointer, which every process paid for at start-up in relocations and dirty
//! pages (docs/ARCHITECTURE.md, goal 6), for a feature only `/api/stats` uses.

use chrono::{DateTime, LocalResult, NaiveDateTime, Utc};
use tz::TimeZone;

/// Where the zone files are looked for when `TZDIR` is not set.
pub const DIRECTORIES: [&str; 3] = ["/usr/share/zoneinfo", "/share/zoneinfo", "/etc/zoneinfo"];

/// A time zone: UTC, or a zone of the tz database.
#[derive(Debug, Clone)]
pub struct Zone {
    name: String,
    rules: Option<TimeZone>,
}

impl Zone {
    pub fn utc() -> Zone {
        Zone {
            name: "UTC".into(),
            rules: None,
        }
    }

    /// The zone called `name` in the system's tz database; `None` when the name is not a
    /// zone name or no readable zone file has it.
    pub fn named(name: &str) -> Option<Zone> {
        let dirs: Vec<String> = match std::env::var("TZDIR") {
            Ok(d) if !d.is_empty() => vec![d],
            _ => DIRECTORIES.iter().map(|d| d.to_string()).collect(),
        };
        Zone::load(name, &dirs)
    }

    /// The zone called `name`, from the first of `dirs` that has a valid zone file for it.
    pub fn load(name: &str, dirs: &[String]) -> Option<Zone> {
        if !is_zone_name(name) {
            return None;
        }
        dirs.iter().find_map(|dir| {
            let bytes = std::fs::read(format!("{dir}/{name}")).ok()?;
            let rules = TimeZone::from_tz_data(&bytes).ok()?;
            Some(Zone {
                name: name.to_string(),
                rules: Some(rules),
            })
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Seconds to add to UTC to get the local time at `t`.
    pub fn offset_at(&self, t: DateTime<Utc>) -> i32 {
        self.offset_at_secs(t.timestamp())
    }

    fn offset_at_secs(&self, unix: i64) -> i32 {
        self.rules
            .as_ref()
            .and_then(|r| r.find_local_time_type(unix).ok())
            .map_or(0, |t| t.ut_offset())
    }

    /// The instants that read `local` on a clock of this zone: none in a gap of a clock
    /// change, two (earliest first) in an overlap.
    pub fn from_local(&self, local: NaiveDateTime) -> LocalResult<DateTime<Utc>> {
        let wall = local.and_utc().timestamp();
        // Clock changes are days apart, so the offsets in force a day either side are the
        // only ones `local` can have been read with.
        let mut found: Vec<i64> = [wall - 86_400, wall, wall + 86_400]
            .into_iter()
            .map(|probe| self.offset_at_secs(probe))
            .map(|offset| wall - i64::from(offset))
            .filter(|&utc| wall - i64::from(self.offset_at_secs(utc)) == utc)
            .collect();
        found.sort_unstable();
        found.dedup();
        let instant = |s: i64| DateTime::from_timestamp(s, 0).unwrap_or_default();
        match found[..] {
            [] => LocalResult::None,
            [one] => LocalResult::Single(instant(one)),
            [first, .., last] => LocalResult::Ambiguous(instant(first), instant(last)),
        }
    }
}

/// `Area/City` style names only: letters, digits, `_`, `+`, `-`, separated by single
/// slashes. No dots, so no `..`, no `zone.tab`; no leading slash, so no absolute path; no
/// POSIX rule strings.
fn is_zone_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.split('/').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-'))
        })
}

#[cfg(test)]
#[path = "zone_tests.rs"]
mod tests;
