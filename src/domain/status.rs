//! Card statuses: the nine columns, their owners, and the spellings agents use for them
//! (docs/BEHAVIOR.md, B.1.4).

use serde::Serialize;

use super::Invalid;
use super::pyrepr::repr_str;

/// The nine columns in UI order.
pub const STATUSES: [&str; 9] = [
    "backlog",
    "approved",
    "analyst",
    "in_progress",
    "testing",
    "uat",
    "done",
    "blocked",
    "cancelled",
];

/// Statuses that end a card's life.
pub const RESOLVED_STATUSES: [&str; 2] = ["done", "cancelled"];

/// Spellings agents and people use for columns, mapped to the canonical id.
const ALIASES: &[(&str, &str)] = &[
    ("todo", "backlog"),
    ("бэклог", "backlog"),
    ("согласовано", "approved"),
    ("analysis", "analyst"),
    ("analytics", "analyst"),
    ("аналитика", "analyst"),
    ("inprogress", "in_progress"),
    ("wip", "in_progress"),
    ("doing", "in_progress"),
    ("в_работе", "in_progress"),
    ("review", "testing"),
    ("qa", "testing"),
    ("тестирование", "testing"),
    ("acceptance", "uat"),
    ("приёмка", "uat"),
    ("приемка", "uat"),
    ("closed", "done"),
    ("закрыто", "done"),
    ("заблокировано", "blocked"),
    ("canceled", "cancelled"),
    ("отменено", "cancelled"),
];

/// `"In progress"`, `"in-progress"`, `"Testing"`, `"В работе"` -> the canonical id.
///
/// Trims, lowercases, turns `-` and spaces into `_`, accepts canonical ids and aliases,
/// and retries an alias with the underscores removed (so `"InProgress"` works).
pub fn parse_status(value: &str) -> Result<&'static str, Invalid> {
    let key = value.trim().to_lowercase().replace(['-', ' '], "_");
    if let Some(s) = STATUSES.iter().find(|s| **s == key) {
        return Ok(s);
    }
    if let Some(s) = alias(&key) {
        return Ok(s);
    }
    if let Some(s) = alias(&key.replace('_', "")) {
        return Ok(s);
    }
    Err(Invalid(format!(
        "unknown status: {}; valid: {}",
        repr_str(value),
        STATUSES.join(", ")
    )))
}

fn alias(key: &str) -> Option<&'static str> {
    ALIASES.iter().find(|(a, _)| *a == key).map(|(_, s)| *s)
}

/// Whether a canonical status ends a card's life.
pub fn is_resolved(status: &str) -> bool {
    RESOLVED_STATUSES.contains(&status)
}

/// One column's metadata, as `GET /api/statuses` serves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct StatusMeta {
    pub id: &'static str,
    pub title: &'static str,
    pub owner: &'static str,
}

/// Column metadata in UI order.
pub fn status_meta() -> [StatusMeta; 9] {
    const fn m(id: &'static str, title: &'static str, owner: &'static str) -> StatusMeta {
        StatusMeta { id, title, owner }
    }
    [
        m("backlog", "Backlog", "user"),
        m("approved", "Approved", "agent"),
        m("analyst", "Analyst", "agent"),
        m("in_progress", "In progress", "agent"),
        m("testing", "Testing", "agent"),
        m("uat", "UAT", "user"),
        m("done", "Done", "user"),
        m("blocked", "Blocked", "any"),
        m("cancelled", "Cancelled", "user"),
    ]
}

/// A status as its column title (`in_progress` -> `In progress`), as worker prompts and
/// sync comments name it; an unknown status is returned as is.
pub fn status_title(status: &str) -> &str {
    status_meta()
        .into_iter()
        .find(|m| m.id == status)
        .map_or(status, |m| m.title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_ids_pass_through() {
        for s in STATUSES {
            assert_eq!(parse_status(s), Ok(s));
        }
    }

    #[test]
    fn case_spaces_and_dashes_are_normalized() {
        assert_eq!(parse_status("  In progress "), Ok("in_progress"));
        assert_eq!(parse_status("in-progress"), Ok("in_progress"));
        assert_eq!(parse_status("TESTING"), Ok("testing"));
        assert_eq!(parse_status("InProgress"), Ok("in_progress"));
    }

    #[test]
    fn english_aliases() {
        let cases = [
            ("todo", "backlog"),
            ("analysis", "analyst"),
            ("analytics", "analyst"),
            ("wip", "in_progress"),
            ("doing", "in_progress"),
            ("in progress", "in_progress"),
            ("review", "testing"),
            ("QA", "testing"),
            ("acceptance", "uat"),
            ("closed", "done"),
            ("canceled", "cancelled"),
        ];
        for (input, want) in cases {
            assert_eq!(parse_status(input), Ok(want), "{input}");
        }
    }

    #[test]
    fn russian_aliases() {
        let cases = [
            ("Бэклог", "backlog"),
            ("согласовано", "approved"),
            ("Аналитика", "analyst"),
            ("В работе", "in_progress"),
            ("тестирование", "testing"),
            ("Приёмка", "uat"),
            ("приемка", "uat"),
            ("закрыто", "done"),
            ("заблокировано", "blocked"),
            ("отменено", "cancelled"),
        ];
        for (input, want) in cases {
            assert_eq!(parse_status(input), Ok(want), "{input}");
        }
    }

    #[test]
    fn unknown_status_lists_the_valid_ids() {
        assert_eq!(
            parse_status("later").unwrap_err().0,
            "unknown status: 'later'; valid: backlog, approved, analyst, in_progress, \
             testing, uat, done, blocked, cancelled"
        );
    }

    #[test]
    fn resolved_statuses() {
        assert!(is_resolved("done"));
        assert!(is_resolved("cancelled"));
        assert!(!is_resolved("blocked"));
    }

    #[test]
    fn a_status_title_is_its_column_title() {
        assert_eq!(status_title("analyst"), "Analyst");
        assert_eq!(status_title("in_progress"), "In progress");
        assert_eq!(status_title("testing"), "Testing");
        assert_eq!(status_title("later"), "later");
    }

    #[test]
    fn meta_is_in_ui_order_with_owners() {
        let meta = status_meta();
        let ids: Vec<&str> = meta.iter().map(|m| m.id).collect();
        assert_eq!(ids, STATUSES);
        assert_eq!(meta[3].title, "In progress");
        assert_eq!(meta[7].owner, "any");
        let json = serde_json::to_string(&meta[0]).unwrap();
        assert_eq!(json, r#"{"id":"backlog","title":"Backlog","owner":"user"}"#);
    }
}
