//! The one-shot import of a plan file into a project (docs/BEHAVIOR.md, B.4.1). Running it
//! again creates nothing twice: a line whose title is already a card of the project
//! (archived ones count) is skipped.

use std::collections::HashSet;
use std::path::Path;

use rusqlite::Connection;
use serde::Serialize;

use super::parse::{ParsedTask, parse_plan_md};
use crate::store::task_ops::{self, NewTask};
use crate::store::{Result, Store};

/// Actor of imported cards; a quiet actor for the live feed.
pub const IMPORT_ACTOR: &str = "plan-import";
/// Longer titles are shortened to this many characters (ending in an ellipsis).
pub const MAX_TITLE: usize = 120;

/// What an import did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub created: usize,
    pub skipped: usize,
}

impl Counts {
    pub fn add(&mut self, other: Counts) {
        self.created += other.created;
        self.skipped += other.skipped;
    }
}

/// Read `file` and import it in one transaction.
pub fn import_plan_md(store: &Store, project_id: &str, file: &Path) -> Result<Counts> {
    let text = std::fs::read_to_string(file)?;
    store.write(|tx| import_text(tx, project_id, &text))
}

/// Import the cards of a plan text into `project_id`.
pub fn import_text(conn: &Connection, project_id: &str, text: &str) -> Result<Counts> {
    let mut known = existing_titles(conn, project_id)?;
    let mut counts = Counts::default();
    for task in parse_plan_md(text) {
        let (title, extra) = shorten(&task.title);
        let seen = [&title, &task.title, &task.raw_title]
            .iter()
            .any(|t| known.contains(t.as_str()));
        if seen {
            counts.skipped += 1;
            continue;
        }
        let mut new = NewTask::new(&title, project_id);
        new.status = status_of(&task).into();
        new.description = format!("{}{extra}", section_prefix(&task));
        task_ops::create(conn, &new, IMPORT_ACTOR)?;
        known.insert(title);
        counts.created += 1;
    }
    Ok(counts)
}

fn existing_titles(conn: &Connection, project_id: &str) -> Result<HashSet<String>> {
    let mut st = conn.prepare("SELECT title FROM tasks WHERE project_id=?1")?;
    let rows = st.query_map([project_id], |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The stored title and the text for the description: a title over [`MAX_TITLE`]
/// characters is cut and its full text moves to the description.
fn shorten(title: &str) -> (String, String) {
    if title.chars().count() <= MAX_TITLE {
        return (title.to_string(), String::new());
    }
    let cut: String = title.chars().take(MAX_TITLE - 1).collect();
    (format!("{}…", cut.trim_end()), format!("{title}\n\n"))
}

fn section_prefix(task: &ParsedTask) -> String {
    match &task.section_label {
        Some(label) => format!("_From section:_ **{label}**\n\n"),
        None => String::new(),
    }
}

/// A ticked box means done, unless the section is Cancelled.
fn status_of(task: &ParsedTask) -> &'static str {
    if task.done && task.status != "cancelled" {
        "done"
    } else {
        task.status
    }
}

#[cfg(test)]
#[path = "import_tests.rs"]
mod tests;
