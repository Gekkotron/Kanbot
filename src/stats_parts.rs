//! The statistics rows with their times parsed once, whole and split by project, so the
//! per-project table reads each project's own rows instead of every row once per project.

use std::collections::HashMap;

use chrono::{DateTime, Utc};

use super::{Rows, Slot};
use crate::domain::time::parse_iso;

/// Some rows, in their original order. Rows whose time does not parse are left out.
#[derive(Default)]
pub(super) struct Part<'a> {
    /// (card, time, to_status), oldest first.
    pub moves: Vec<(&'a str, DateTime<Utc>, &'a str)>,
    /// (card, time) of the `✅ merged #N` comments, oldest first.
    pub merged: Vec<(&'a str, DateTime<Utc>)>,
    /// A worker row and its start.
    pub slots: Vec<(&'a Slot, DateTime<Utc>)>,
}

/// Every row, and the rows of each project.
#[derive(Default)]
pub(super) struct Parts<'a> {
    pub all: Part<'a>,
    by_project: HashMap<&'a str, Part<'a>>,
}

impl<'a> Parts<'a> {
    pub fn new(rows: &'a Rows, slots: &'a [Slot]) -> Self {
        let mut p = Parts::default();
        for m in &rows.moves {
            if let Some(t) = parse_iso(&m.ts) {
                let e = (m.task_id.as_str(), t, m.to_status.as_str());
                p.all.moves.push(e);
                p.project(&m.project_id).moves.push(e);
            }
        }
        for m in &rows.merged {
            if let Some(t) = parse_iso(&m.ts) {
                let e = (m.task_id.as_str(), t);
                p.all.merged.push(e);
                p.project(&m.project_id).merged.push(e);
            }
        }
        for s in slots {
            if let Some(t) = parse_iso(&s.started) {
                p.all.slots.push((s, t));
                p.project(&s.project_id).slots.push((s, t));
            }
        }
        p
    }

    fn project(&mut self, id: &'a str) -> &mut Part<'a> {
        self.by_project.entry(id).or_default()
    }

    /// The rows of project `id`; none when it has no rows.
    pub fn of(&self, id: &str) -> Option<&Part<'a>> {
        self.by_project.get(id)
    }
}
