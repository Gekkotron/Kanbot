//! Cards: the public task JSON and the read side (docs/BEHAVIOR.md, B.1.6). Writes live in
//! [`super::task_ops`].

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row};
use serde::Serialize;

use super::agent_status::{self, AgentStatus};
use super::attachments::{self, Attachment};
use super::blockers;
use super::history::{self, HistoryRow};
use super::{Result, StoreError};

/// A card link, `{type, value}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Link {
    #[serde(rename = "type")]
    pub type_: String,
    pub value: String,
}

/// The task JSON, in the field order clients see.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub status: String,
    pub priority: String,
    pub size: String,
    pub assignee: Option<String>,
    pub description: String,
    pub acceptance: String,
    pub external_blocker: Option<String>,
    pub created_at: String,
    pub moved_at: String,
    pub column_order: i64,
    pub project_id: String,
    pub archived_at: Option<String>,
    pub links: Vec<Link>,
    pub history: Vec<HistoryRow>,
    pub history_total: i64,
    pub blockers: Vec<String>,
    pub agent: Option<AgentStatus>,
    pub attachments: Vec<Attachment>,
}

pub(super) const COLUMNS: &str = "id, title, status, priority, size, assignee, description, \
     acceptance, external_blocker, created_at, moved_at, column_order, project_id, archived_at";

fn from_row(r: &Row) -> rusqlite::Result<Task> {
    Ok(Task {
        id: r.get(0)?,
        title: r.get(1)?,
        status: r.get(2)?,
        priority: r.get(3)?,
        size: r.get(4)?,
        assignee: r.get(5)?,
        description: r.get(6)?,
        acceptance: r.get(7)?,
        external_blocker: r.get(8)?,
        created_at: r.get(9)?,
        moved_at: r.get(10)?,
        column_order: r.get(11)?,
        project_id: r.get(12)?,
        archived_at: r.get(13)?,
        links: Vec::new(),
        history: Vec::new(),
        history_total: 0,
        blockers: Vec::new(),
        agent: None,
        attachments: Vec::new(),
    })
}

/// Whether a card with this id exists.
pub fn exists(conn: &Connection, id: &str) -> Result<bool> {
    Ok(conn
        .query_row("SELECT 1 FROM tasks WHERE id=?1", [id], |_| Ok(()))
        .optional()?
        .is_some())
}

/// `NotFound("task <id> not found")` unless the card exists.
pub fn require_exists(conn: &Connection, id: &str) -> Result<()> {
    if exists(conn, id)? {
        Ok(())
    } else {
        Err(not_found(id))
    }
}

pub(super) fn not_found(id: &str) -> StoreError {
    StoreError::NotFound(format!("task {id} not found"))
}

/// Which cards [`list`] returns.
#[derive(Debug, Clone, Copy, Default)]
pub struct ListQuery<'a> {
    pub status: Option<&'a str>,
    /// Only cards assigned to exactly this name.
    pub assignee: Option<&'a str>,
    pub project_id: Option<&'a str>,
    pub include_archived: bool,
}

/// Cards sorted by (status, column_order, id), with links, blockers and attachments but no
/// history.
pub fn list(conn: &Connection, att_dir: &Path, q: &ListQuery) -> Result<Vec<Task>> {
    let mut sql = format!("SELECT {COLUMNS} FROM tasks WHERE (?1 IS NULL OR status = ?1) ");
    sql.push_str("AND (?2 IS NULL OR project_id = ?2) AND (?3 IS NULL OR assignee = ?3) ");
    if !q.include_archived {
        sql.push_str("AND archived_at IS NULL ");
    }
    sql.push_str("ORDER BY status, column_order, id");
    let mut st = conn.prepare(&sql)?;
    let mut tasks: Vec<Task> = st
        .query_map(
            rusqlite::params![q.status, q.project_id, q.assignee],
            from_row,
        )?
        .collect::<rusqlite::Result<_>>()?;
    attach_related(conn, att_dir, &mut tasks)?;
    Ok(tasks)
}

/// Non-archived cards whose title or description contains `query` (case-insensitive,
/// already trimmed by the caller), in list order.
pub fn search(
    conn: &Connection,
    att_dir: &Path,
    query: &str,
    project_id: Option<&str>,
) -> Result<Vec<Task>> {
    let needle = query.to_lowercase();
    let q = ListQuery {
        project_id,
        ..ListQuery::default()
    };
    Ok(list(conn, att_dir, &q)?
        .into_iter()
        .filter(|t| {
            t.title.to_lowercase().contains(&needle)
                || t.description.to_lowercase().contains(&needle)
        })
        .collect())
}

/// How many archived cards a project has.
pub fn archived_count(conn: &Connection, project_id: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM tasks WHERE project_id=?1 AND archived_at IS NOT NULL",
        [project_id],
        |r| r.get(0),
    )?)
}

/// A full card. `history_limit` keeps only the newest N history rows (`None`: all);
/// `history_total` always counts every row.
pub fn get(
    conn: &Connection,
    att_dir: &Path,
    id: &str,
    history_limit: Option<usize>,
) -> Result<Option<Task>> {
    let found = conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM tasks WHERE id=?1"),
            [id],
            from_row,
        )
        .optional()?;
    let Some(task) = found else { return Ok(None) };
    let mut tasks = vec![task];
    attach_related(conn, att_dir, &mut tasks)?;
    let mut task = tasks.remove(0);
    task.history_total = history::count(conn, id)?;
    task.history = history::for_task(conn, id, history_limit)?;
    task.agent = agent_status::get(conn, id)?;
    Ok(Some(task))
}

/// Like [`get`], but a missing card is `NotFound`.
pub fn get_required(
    conn: &Connection,
    att_dir: &Path,
    id: &str,
    history_limit: Option<usize>,
) -> Result<Task> {
    get(conn, att_dir, id, history_limit)?.ok_or_else(|| not_found(id))
}

/// Load links, blockers and attachments for many cards with a few queries.
fn attach_related(conn: &Connection, att_dir: &Path, tasks: &mut [Task]) -> Result<()> {
    if tasks.is_empty() {
        return Ok(());
    }
    let ids: Vec<String> = tasks.iter().map(|t| t.id.clone()).collect();
    let mut links: HashMap<String, Vec<Link>> = HashMap::new();
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(",");
        let mut st = conn.prepare(&format!(
            "SELECT task_id, type, value FROM task_links WHERE task_id IN ({marks}) \
             ORDER BY type, value"
        ))?;
        let rows = st.query_map(rusqlite::params_from_iter(chunk), |r| {
            Ok((
                r.get::<_, String>(0)?,
                Link {
                    type_: r.get(1)?,
                    value: r.get(2)?,
                },
            ))
        })?;
        for row in rows {
            let (t, l) = row?;
            links.entry(t).or_default().push(l);
        }
    }
    let mut blocks = blockers::for_tasks(conn, &ids)?;
    let mut atts = attachments::for_tasks(conn, att_dir, &ids)?;
    for t in tasks {
        t.links = links.remove(&t.id).unwrap_or_default();
        t.blockers = blocks.remove(&t.id).unwrap_or_default();
        t.attachments = atts.remove(&t.id).unwrap_or_default();
    }
    Ok(())
}
