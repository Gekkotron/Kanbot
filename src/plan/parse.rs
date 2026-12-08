//! The loose plan parser (docs/BEHAVIOR.md, B.4.1): `##` headings pick the column, every
//! `- [ ]` line under one is a card.

use std::sync::LazyLock;

use regex::Regex;

/// Normalized heading -> canonical status.
const HEADINGS: &[(&str, &str)] = &[
    ("backlog", "backlog"),
    ("бэклог", "backlog"),
    ("approved", "approved"),
    ("согласовано", "approved"),
    ("analyst", "analyst"),
    ("analytics", "analyst"),
    ("аналитика", "analyst"),
    ("in progress", "in_progress"),
    ("wip", "in_progress"),
    ("in_progress", "in_progress"),
    ("в работе", "in_progress"),
    ("testing", "testing"),
    ("qa", "testing"),
    ("тестирование", "testing"),
    ("uat", "uat"),
    ("acceptance", "uat"),
    ("приёмка", "uat"),
    ("приемка", "uat"),
    ("done", "done"),
    ("closed", "done"),
    ("закрыто", "done"),
    ("blocked", "blocked"),
    ("заблокировано", "blocked"),
    ("cancelled", "cancelled"),
    ("canceled", "cancelled"),
    ("отменено", "cancelled"),
];

/// Template placeholder lines that are not cards.
const PLACEHOLDERS: [&str; 2] = ["(new tasks land here)", "(новые задачи попадают сюда)"];

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("static pattern")
}

static HEADING: LazyLock<Regex> = LazyLock::new(|| re(r"^##+\s+(.+?)\s*$"));
static TASK: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*-\s*\[([ xX])\]\s+(.+?)\s*$"));
static MARKS: LazyLock<Regex> = LazyLock::new(|| re(r"\*\*|__|`"));
static EDGES: LazyLock<Regex> = LazyLock::new(|| re(r"^[*_\s]+|[*_\s]+$"));
static SPACES: LazyLock<Regex> = LazyLock::new(|| re(r"\s+"));
static NON_WORD: LazyLock<Regex> = LazyLock::new(|| re(r"[^\w\s]"));

/// One `- [ ]` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTask {
    /// The cleaned title.
    pub title: String,
    /// The box was ticked.
    pub done: bool,
    /// The section's column, `backlog` for a loose section.
    pub status: &'static str,
    /// The cleaned heading of a loose section; `None` for a column heading.
    pub section_label: Option<String>,
    /// The text as written, so a re-import recognizes older spellings.
    pub raw_title: String,
}

/// Strip emphasis and code marks, edge punctuation (`*`, `_`, spaces) and repeated spaces.
pub fn clean_title(raw: &str) -> String {
    let t = MARKS.replace_all(raw, "");
    let t = EDGES.replace_all(t.trim(), "");
    SPACES.replace_all(&t, " ").into_owned()
}

fn norm_heading(s: &str) -> String {
    NON_WORD
        .replace_all(&s.trim().to_lowercase(), "")
        .trim()
        .to_string()
}

fn column(heading: &str) -> Option<&'static str> {
    let key = norm_heading(heading);
    HEADINGS.iter().find(|(h, _)| *h == key).map(|(_, s)| *s)
}

/// The cards of a plan file, in order. Lines before the first `##` heading are ignored.
pub fn parse_plan_md(text: &str) -> Vec<ParsedTask> {
    let mut out = Vec::new();
    let mut section: Option<(&'static str, Option<String>)> = None;
    for line in text.lines() {
        if let Some(m) = HEADING.captures(line) {
            let heading = m[1].trim();
            section = Some(match column(heading) {
                Some(status) => (status, None),
                None => ("backlog", Some(clean_title(heading))),
            });
            continue;
        }
        let Some((status, label)) = &section else {
            continue;
        };
        let Some(m) = TASK.captures(line) else {
            continue;
        };
        let title = clean_title(&m[2]);
        if title.is_empty() || PLACEHOLDERS.contains(&title.to_lowercase().as_str()) {
            continue;
        }
        out.push(ParsedTask {
            title,
            done: m[1].eq_ignore_ascii_case("x"),
            status,
            section_label: label.clone(),
            raw_title: m[2].trim().to_string(),
        });
    }
    out
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;
