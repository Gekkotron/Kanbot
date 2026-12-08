//! Board snapshots (docs/BEHAVIOR.md, B.1.10).

use std::path::{Path, PathBuf};

use chrono::Utc;
use rusqlite::Connection;
use serde_json::{Value, json};

use super::tasks::{self, ListQuery};
use super::{Result, projects};
use crate::domain::time::now_iso;

/// The whole board as one JSON value: every project and every card (archived ones too)
/// with its full history. `schema_version` is the stale `5` clients have always seen.
pub fn snapshot(conn: &Connection, att_dir: &Path) -> Result<Value> {
    let query = ListQuery {
        include_archived: true,
        ..ListQuery::default()
    };
    let mut cards = Vec::new();
    for t in tasks::list(conn, att_dir, &query)? {
        cards.push(tasks::get_required(conn, att_dir, &t.id, None)?);
    }
    Ok(json!({
        "exported_at": now_iso(),
        "schema_version": 5,
        "projects": projects::list(conn, true)?,
        "tasks": cards,
    }))
}

/// Write the snapshot to `<dir>/YYYY-MM-DD.json` (indent 2, non-ASCII kept as is).
pub fn save(conn: &Connection, att_dir: &Path, dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let file = dir.join(format!("{}.json", Utc::now().format("%Y-%m-%d")));
    std::fs::write(
        &file,
        serde_json::to_string_pretty(&snapshot(conn, att_dir)?)?,
    )?;
    Ok(file)
}
