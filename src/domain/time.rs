//! Timestamps. SQL compares them as strings, so the format is part of the contract:
//! `2026-12-08T10:11:12+00:00`, UTC, 1 s resolution (docs/BEHAVIOR.md, B.0).

use chrono::{DateTime, NaiveDateTime, Utc};

const FORMAT: &str = "%Y-%m-%dT%H:%M:%S+00:00";

/// The current time in the stored format. The one clock read of the code base.
pub fn now_iso() -> String {
    format_iso(Utc::now())
}

/// A UTC time in the stored format.
pub fn format_iso(t: DateTime<Utc>) -> String {
    t.format(FORMAT).to_string()
}

/// Parse an ISO 8601 time (`Z`, any offset, fractional seconds, or no zone meaning UTC).
pub fn parse_iso(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.with_timezone(&Utc));
    }
    NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
        .ok()
        .map(|t| t.and_utc())
}

/// Rewrite an ISO 8601 time into the stored format; `None` if it does not parse.
/// Used for the `Z` times of imported JSON worker files.
pub fn normalize_iso(s: &str) -> Option<String> {
    parse_iso(s).map(format_iso)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_has_the_stored_shape() {
        let now = now_iso();
        assert_eq!(now.len(), 25, "{now}");
        assert!(now.ends_with("+00:00"), "{now}");
        assert_eq!(normalize_iso(&now).as_deref(), Some(now.as_str()));
    }

    #[test]
    fn z_times_become_plus_zero() {
        assert_eq!(
            normalize_iso("2026-12-07T10:00:00Z").as_deref(),
            Some("2026-12-07T10:00:00+00:00")
        );
    }

    #[test]
    fn offsets_are_converted_to_utc_and_fractions_dropped() {
        assert_eq!(
            normalize_iso("2026-12-07T12:00:00.987+02:00").as_deref(),
            Some("2026-12-07T10:00:00+00:00")
        );
        assert_eq!(
            normalize_iso("2026-12-07T10:00:00").as_deref(),
            Some("2026-12-07T10:00:00+00:00")
        );
    }

    #[test]
    fn junk_does_not_parse() {
        assert_eq!(normalize_iso("UTC"), None);
        assert_eq!(normalize_iso(""), None);
    }
}
