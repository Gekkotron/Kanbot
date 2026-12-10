//! Card writes (docs/BEHAVIOR.md, B.1.5): every function runs on the caller's connection,
//! so the caller's `Store::write` makes the card change and its history row one
//! transaction. All validation lives here, so REST and MCP share it.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use super::history;
use super::projects;
use super::tasks::{not_found, require_exists};
use super::{Result, StoreError, meta};
use crate::domain::actor::resets_review_budget;
use crate::domain::links::{normalize_links, parse_link};
use crate::domain::priority::{parse_priority, parse_size};
use crate::domain::status::parse_status;
use crate::domain::time::now_iso;

/// A card to create. Status, priority and size are free text, parsed on create.
#[derive(Debug, Clone)]
pub struct NewTask {
    pub title: String,
    pub status: String,
    pub priority: String,
    pub size: String,
    pub description: String,
    pub acceptance: String,
    pub assignee: Option<String>,
    pub external_blocker: Option<String>,
    /// `{type, value}` objects (the `link_type` alias is accepted).
    pub links: Vec<Value>,
    /// An explicit id; otherwise the next `T-nnn`.
    pub id: Option<String>,
    pub project_id: String,
}

impl NewTask {
    pub fn new(title: &str, project_id: &str) -> Self {
        NewTask {
            title: title.into(),
            status: "backlog".into(),
            priority: "normal".into(),
            size: "M".into(),
            description: String::new(),
            acceptance: String::new(),
            assignee: None,
            external_blocker: None,
            links: Vec::new(),
            id: None,
            project_id: project_id.into(),
        }
    }
}

/// Fields to change; `None` leaves a field alone.
#[derive(Debug, Clone, Default)]
pub struct TaskPatch {
    pub title: Option<String>,
    pub priority: Option<String>,
    pub size: Option<String>,
    pub description: Option<String>,
    pub acceptance: Option<String>,
    /// `""` clears the external blocker.
    pub external_blocker: Option<String>,
}

pub(super) fn next_column_order(
    conn: &Connection,
    project_id: &str,
    status: &str,
    except: Option<&str>,
) -> Result<i64> {
    let max: i64 = conn.query_row(
        "SELECT COALESCE(MAX(column_order), -1) FROM tasks \
         WHERE status=?1 AND project_id=?2 AND id != ?3",
        params![status, project_id, except.unwrap_or("")],
        |r| r.get(0),
    )?;
    Ok(max + 1)
}

/// Put a card at `index` of its column and renumber the column 0..n-1.
fn place_in_column(
    conn: &Connection,
    id: &str,
    project_id: &str,
    status: &str,
    index: i64,
) -> Result<()> {
    let mut st = conn.prepare(
        "SELECT id FROM tasks WHERE project_id=?1 AND status=?2 AND id != ?3 \
         AND archived_at IS NULL ORDER BY column_order, id",
    )?;
    let mut ids: Vec<String> = st
        .query_map(params![project_id, status, id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let at = index.clamp(0, ids.len() as i64) as usize;
    ids.insert(at, id.to_string());
    for (i, tid) in ids.iter().enumerate() {
        conn.execute(
            "UPDATE tasks SET column_order=?1 WHERE id=?2",
            params![i as i64, tid],
        )?;
    }
    Ok(())
}

/// Create a card; returns its id.
pub fn create(conn: &Connection, new: &NewTask, actor: &str) -> Result<String> {
    let status = parse_status(&new.status)?;
    let priority = parse_priority(&new.priority)?;
    let size = parse_size(&new.size)?;
    if new.title.trim().is_empty() {
        return Err(StoreError::Invalid("title must not be empty".into()));
    }
    let links = normalize_links(&new.links)?;
    if projects::get(conn, &new.project_id)?.is_none() {
        let known: Vec<String> = projects::list(conn, true)?
            .into_iter()
            .map(|p| p.id)
            .collect();
        return Err(StoreError::Invalid(format!(
            "unknown project: {} (known: {})",
            new.project_id,
            known.join(", ")
        )));
    }
    let id = match &new.id {
        Some(id) => id.clone(),
        None => meta::allocate_task_id(conn)?,
    };
    let ts = now_iso();
    let order = next_column_order(conn, &new.project_id, status, None)?;
    let non_empty = |v: &Option<String>| v.clone().filter(|s| !s.is_empty());
    conn.execute(
        "INSERT INTO tasks (id, title, status, priority, size, assignee, description, \
         acceptance, external_blocker, created_at, moved_at, column_order, project_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11, ?12)",
        params![
            id,
            new.title.trim(),
            status,
            priority,
            size,
            non_empty(&new.assignee),
            new.description,
            new.acceptance,
            non_empty(&new.external_blocker),
            ts,
            order,
            new.project_id
        ],
    )?;
    for (type_, value) in links {
        conn.execute(
            "INSERT OR IGNORE INTO task_links (task_id, type, value) VALUES (?1, ?2, ?3)",
            [&id, &type_, &value],
        )?;
    }
    history::insert(conn, &id, &ts, actor, "create", (None, Some(status)), None)?;
    Ok(id)
}

/// Move a card to `to_status` (any status to any status). Moving into its own column only
/// reorders it and records the comment. `expected_from` makes the move conditional.
pub fn move_to(
    conn: &Connection,
    id: &str,
    to_status: &str,
    actor: &str,
    comment: Option<&str>,
    column_order: Option<i64>,
    expected_from: Option<&str>,
) -> Result<()> {
    let to = parse_status(to_status)?;
    let expected = expected_from.map(parse_status).transpose()?;
    let ts = now_iso();
    let (from, project_id): (String, String) = conn
        .query_row(
            "SELECT status, project_id FROM tasks WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| not_found(id))?;
    if let Some(exp) = expected.filter(|e| *e != from) {
        return Err(StoreError::Conflict(format!(
            "task {id} is in '{from}', not '{exp}' — someone else moved it; re-read the card \
             before acting"
        )));
    }
    if from == to {
        if let Some(order) = column_order {
            place_in_column(conn, id, &project_id, to, order)?;
        }
        if let Some(c) = comment.filter(|c| !c.is_empty()) {
            history::insert(conn, id, &ts, actor, "comment", (None, None), Some(c))?;
        }
        return Ok(());
    }
    conn.execute(
        "UPDATE tasks SET status=?1, moved_at=?2 WHERE id=?3",
        params![to, ts, id],
    )?;
    match column_order {
        None => {
            let order = next_column_order(conn, &project_id, to, Some(id))?;
            conn.execute(
                "UPDATE tasks SET column_order=?1 WHERE id=?2",
                params![order, id],
            )?;
        }
        Some(order) => place_in_column(conn, id, &project_id, to, order)?,
    }
    history::insert(
        conn,
        id,
        &ts,
        actor,
        "move",
        (Some(&from), Some(to)),
        comment,
    )?;
    if from == "blocked" && resets_review_budget(Some(actor)) {
        // A person unblocking a card is the "try again" signal: a fresh review budget.
        conn.execute("DELETE FROM command_runs WHERE task_id=?1", [id])?;
    }
    Ok(())
}

/// Set (or clear, with `None` or blank) the assignee. No-op when unchanged.
pub fn assign(conn: &Connection, id: &str, assignee: Option<&str>, actor: &str) -> Result<()> {
    let new = assignee.map(str::trim).filter(|s| !s.is_empty());
    let current: Option<String> = conn
        .query_row("SELECT assignee FROM tasks WHERE id=?1", [id], |r| r.get(0))
        .optional()?
        .ok_or_else(|| not_found(id))?;
    if current.as_deref() == new {
        return Ok(());
    }
    conn.execute("UPDATE tasks SET assignee=?1 WHERE id=?2", params![new, id])?;
    let comment = format!("assignee → {}", new.unwrap_or("—"));
    history::insert(
        conn,
        id,
        &now_iso(),
        actor,
        "assign",
        (None, None),
        Some(&comment),
    )
}

/// Add a comment (stored as written, not stripped).
pub fn comment(conn: &Connection, id: &str, text: &str, actor: &str) -> Result<()> {
    if text.trim().is_empty() {
        return Err(StoreError::Invalid("comment text must not be empty".into()));
    }
    require_exists(conn, id)?;
    history::insert(
        conn,
        id,
        &now_iso(),
        actor,
        "comment",
        (None, None),
        Some(text),
    )
}

/// Attach a link; `false` when the card already had it. Writes no history row.
pub fn add_link(conn: &Connection, id: &str, type_: &str, value: &str) -> Result<bool> {
    let (type_, value) = parse_link(type_, value)?;
    require_exists(conn, id)?;
    let n = conn.execute(
        "INSERT OR IGNORE INTO task_links (task_id, type, value) VALUES (?1, ?2, ?3)",
        [id, &type_, &value],
    )?;
    Ok(n > 0)
}

/// Update the given fields. Only fields whose value changes are written, and the history
/// row lists just those. A call that changes nothing writes nothing.
pub fn update_fields(conn: &Connection, id: &str, patch: &TaskPatch, actor: &str) -> Result<()> {
    let title = patch.title.as_deref().map(str::trim);
    if title == Some("") {
        return Err(StoreError::Invalid("title must not be empty".into()));
    }
    let priority = patch.priority.as_deref().map(parse_priority).transpose()?;
    let size = patch.size.as_deref().map(parse_size).transpose()?;
    let blocker = patch
        .external_blocker
        .as_deref()
        .map(|b| b.trim().to_string());
    let current: [Option<String>; 6] = conn
        .query_row(
            "SELECT title, priority, size, description, acceptance, external_blocker \
             FROM tasks WHERE id=?1",
            [id],
            |r| {
                Ok([
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ])
            },
        )
        .optional()?
        .ok_or_else(|| not_found(id))?;
    let blocker = blocker.map(|b| if b.is_empty() { None } else { Some(b) });
    let requested: [(&str, Option<Option<String>>, bool); 6] = [
        ("title", title.map(|v| Some(v.to_string())), false),
        ("priority", priority.map(|v| Some(v.to_string())), true),
        ("size", size.map(|v| Some(v.to_string())), true),
        ("description", patch.description.clone().map(Some), false),
        ("acceptance", patch.acceptance.clone().map(Some), false),
        ("external_blocker", blocker, false),
    ];
    let mut notes = Vec::new();
    for (i, (col, wanted, show)) in requested.iter().enumerate() {
        let Some(new) = wanted else { continue };
        if &current[i] == new {
            continue;
        }
        conn.execute(
            &format!("UPDATE tasks SET {col} = ?1 WHERE id = ?2"),
            params![new, id],
        )?;
        notes.push(if *show {
            format!(
                "{col}: {} → {}",
                shown(current[i].as_deref()),
                shown(new.as_deref())
            )
        } else {
            (*col).to_string()
        });
    }
    if notes.is_empty() {
        return Ok(());
    }
    history::insert(
        conn,
        id,
        &now_iso(),
        actor,
        "update",
        (None, None),
        Some(&notes.join("; ")),
    )
}

/// A value in an update note: `None` when absent, `—` when blank (a card not sized yet).
fn shown(value: Option<&str>) -> &str {
    match value {
        None => "None",
        Some("") => "—",
        Some(v) => v,
    }
}

/// Hide a card from the board (or bring it back) without changing its status. No-op when
/// the card is already in the requested state.
pub fn archive(
    conn: &Connection,
    id: &str,
    archived: bool,
    actor: &str,
    comment: Option<&str>,
) -> Result<()> {
    let current: Option<String> = conn
        .query_row("SELECT archived_at FROM tasks WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or_else(|| not_found(id))?;
    if current.is_some() == archived {
        return Ok(());
    }
    let ts = now_iso();
    conn.execute(
        "UPDATE tasks SET archived_at=?1 WHERE id=?2",
        params![archived.then_some(&ts), id],
    )?;
    let action = if archived { "archive" } else { "unarchive" };
    history::insert(conn, id, &ts, actor, action, (None, None), comment)
}
