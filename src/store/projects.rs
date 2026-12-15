//! Projects (docs/BEHAVIOR.md, B.1.9). The public JSON is [`Project`].

use std::collections::BTreeMap;

use chrono::{Duration, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params, types::Value};
use serde::Serialize;

use super::{Result, StoreError};
use crate::domain::agent::NEEDS_ME_STALE_SECONDS;
use crate::domain::gh_account::parse_gh_user;
use crate::domain::launcher::parse_launcher;
use crate::domain::priority::parse_project_priority;
use crate::domain::time::{format_iso, now_iso};

/// The project JSON, in the field order clients see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub color: String,
    pub icon: String,
    pub sort_order: i64,
    pub archived: bool,
    pub created_at: String,
    pub path: Option<String>,
    pub task_counts: BTreeMap<String, i64>,
    pub total_tasks: i64,
    pub needs_me: i64,
    pub auto_merge: bool,
    pub max_workers: Option<i64>,
    pub priority: String,
    pub description: String,
    pub goal: String,
    /// Kanbot: the dispatcher tops Approved up from agent-ready Backlog cards
    /// (docs/BEHAVIOR.md, A.1.8). Off by default.
    pub auto_refill: bool,
    /// The Approved count auto-refill keeps the project at (1..=50).
    pub refill_min: i64,
    /// Kanbot: which program launches the project's workers, `se` or `orca` (docs/BEHAVIOR.md,
    /// B.1.9). `se` by default; the autopilot routes on it (A.1.6).
    pub launcher: String,
    /// Kanbot: the GitHub account the project's workers push as and the board reads and
    /// reviews its PRs as (docs/BEHAVIOR.md, B.1.9); `None` uses `KANBAN_GH_USER`.
    pub gh_user: Option<String>,
    /// Why the autopilot cannot start workers here; set by `GET /api/projects` when the
    /// autopilot runs, absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

const COLUMNS: &str = "id, name, color, icon, sort_order, archived, created_at, path, \
     auto_merge, max_workers, priority, description, goal, auto_refill, refill_min, launcher, gh_user";

fn from_row(r: &Row) -> rusqlite::Result<Project> {
    Ok(Project {
        id: r.get(0)?,
        name: r.get(1)?,
        color: r.get(2)?,
        icon: r.get(3)?,
        sort_order: r.get(4)?,
        archived: r.get::<_, i64>(5)? != 0,
        created_at: r.get(6)?,
        path: r.get(7)?,
        task_counts: BTreeMap::new(),
        total_tasks: 0,
        needs_me: 0,
        auto_merge: r.get::<_, i64>(8)? != 0,
        max_workers: r.get(9)?,
        priority: r.get(10)?,
        description: r.get(11)?,
        goal: r.get(12)?,
        auto_refill: r.get::<_, i64>(13)? != 0,
        refill_min: r.get(14)?,
        launcher: r.get(15)?,
        gh_user: r.get(16)?,
        problem: None,
    })
}

/// Projects sorted by (sort_order, name) with task counts (archived cards not counted) and
/// `needs_me`. Archived projects only with `include_archived`.
pub fn list(conn: &Connection, include_archived: bool) -> Result<Vec<Project>> {
    let mut sql = format!("SELECT {COLUMNS} FROM projects");
    if !include_archived {
        sql.push_str(" WHERE archived = 0");
    }
    sql.push_str(" ORDER BY sort_order, name");
    let mut st = conn.prepare(&sql)?;
    let mut projects: Vec<Project> = st
        .query_map([], from_row)?
        .collect::<rusqlite::Result<_>>()?;

    let cutoff = format_iso(Utc::now() - Duration::seconds(NEEDS_ME_STALE_SECONDS));
    let mut needs: BTreeMap<String, i64> = BTreeMap::new();
    let mut st = conn.prepare(
        "SELECT t.project_id, COUNT(*) FROM task_agent_status s JOIN tasks t ON t.id = s.task_id \
         WHERE (s.state IN ('question', 'approval') \
         OR (s.state = 'idle' AND TRIM(COALESCE(s.detail, '')) != '' \
         AND EXISTS (SELECT 1 FROM workers w WHERE w.task_id = t.id AND w.state = 'running'))) \
         AND t.archived_at IS NULL \
         AND s.updated_at >= ?1 GROUP BY t.project_id",
    )?;
    for row in st.query_map([cutoff], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    })? {
        let (p, n) = row?;
        needs.insert(p, n);
    }
    let mut counts: BTreeMap<String, BTreeMap<String, i64>> = BTreeMap::new();
    let mut st = conn.prepare(
        "SELECT project_id, status, COUNT(*) FROM tasks WHERE archived_at IS NULL \
         GROUP BY project_id, status ORDER BY project_id, status",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    for row in rows {
        let (p, s, n) = row?;
        counts.entry(p).or_default().insert(s, n);
    }
    for p in &mut projects {
        p.needs_me = needs.get(&p.id).copied().unwrap_or(0);
        p.task_counts = counts.remove(&p.id).unwrap_or_default();
        p.total_tasks = p.task_counts.values().sum();
    }
    Ok(projects)
}

/// One project as stored: task counts and `needs_me` are left empty (only [`list`] fills
/// them), as the board and the PATCH response have always shown it.
pub fn get(conn: &Connection, id: &str) -> Result<Option<Project>> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM projects WHERE id=?1"),
            [id],
            from_row,
        )
        .optional()?)
}

/// The GitHub account project `id` set for itself; `None` when it set none or is gone.
pub fn gh_user_of(conn: &Connection, id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT gh_user FROM projects WHERE id=?1", [id], |r| {
            r.get::<_, Option<String>>(0)
        })
        .optional()?
        .flatten()
        .filter(|u| !u.trim().is_empty()))
}

/// The GitHub account card `task_id`'s project set for itself (see [`gh_user_of`]).
pub fn gh_user_of_task(conn: &Connection, task_id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT p.gh_user FROM tasks t JOIN projects p ON p.id = t.project_id WHERE t.id=?1",
            [task_id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten()
        .filter(|u| !u.trim().is_empty()))
}

fn not_found(id: &str) -> StoreError {
    StoreError::NotFound(format!("project {id} not found"))
}

/// Like [`get`], but a missing project is `NotFound`.
pub fn get_required(conn: &Connection, id: &str) -> Result<Project> {
    get(conn, id)?.ok_or_else(|| not_found(id))
}

/// A project to create.
#[derive(Debug, Clone)]
pub struct NewProject {
    pub id: String,
    pub name: String,
    pub color: String,
    pub icon: String,
    pub sort_order: Option<i64>,
    pub path: Option<String>,
    pub description: String,
    pub goal: String,
}

impl NewProject {
    pub fn new(id: &str, name: &str) -> Self {
        NewProject {
            id: id.into(),
            name: name.into(),
            color: "#F10D30".into(),
            icon: String::new(),
            sort_order: None,
            path: None,
            description: String::new(),
            goal: String::new(),
        }
    }
}

/// Whether `id` is a valid project slug: `^[a-z][a-z0-9-]{1,31}$`.
pub fn valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    (2..=32).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Create a project (`sort_order` defaults to last, `icon` to the name's first letter).
pub fn create(conn: &Connection, new: &NewProject) -> Result<Project> {
    if !valid_id(&new.id) {
        return Err(StoreError::Invalid(
            "project id must match ^[a-z][a-z0-9-]{1,31}$ (lowercase slug)".into(),
        ));
    }
    if get(conn, &new.id)?.is_some() {
        return Err(StoreError::Conflict(format!(
            "project {} already exists",
            new.id
        )));
    }
    let order = match new.sort_order {
        Some(o) => o,
        None => {
            let max: i64 = conn.query_row(
                "SELECT COALESCE(MAX(sort_order), -1) FROM projects",
                [],
                |r| r.get(0),
            )?;
            max + 1
        }
    };
    let icon = if new.icon.is_empty() {
        new.name.chars().take(1).collect::<String>().to_uppercase()
    } else {
        new.icon.clone()
    };
    conn.execute(
        "INSERT INTO projects (id, name, color, icon, sort_order, archived, path, created_at, \
         description, goal) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8, ?9)",
        params![
            new.id,
            new.name,
            new.color,
            icon,
            order,
            new.path,
            now_iso(),
            new.description,
            new.goal
        ],
    )?;
    get_required(conn, &new.id)
}

/// Fields to change; `None` leaves a field alone.
#[derive(Debug, Clone, Default)]
pub struct ProjectPatch {
    pub name: Option<String>,
    pub color: Option<String>,
    pub icon: Option<String>,
    pub sort_order: Option<i64>,
    /// `""` clears the path.
    pub path: Option<String>,
    pub auto_merge: Option<bool>,
    /// `Some(None)` clears the limit (back to the default).
    pub max_workers: Option<Option<i64>>,
    pub priority: Option<String>,
    pub description: Option<String>,
    pub goal: Option<String>,
    pub auto_refill: Option<bool>,
    /// Stored as given; the API clamps it to 1..=50.
    pub refill_min: Option<i64>,
    /// `se` or `orca`.
    pub launcher: Option<String>,
    /// A GitHub login; `""` clears it (back to `KANBAN_GH_USER`).
    pub gh_user: Option<String>,
}

/// Update a project; no fields returns it as it is.
pub fn update(conn: &Connection, id: &str, patch: &ProjectPatch) -> Result<Project> {
    if let Some(p) = &patch.priority {
        parse_project_priority(p)?;
    }
    if let Some(l) = &patch.launcher {
        parse_launcher(l)?;
    }
    let gh_user = match &patch.gh_user {
        Some(u) => Some(parse_gh_user(u)?.map_or(Value::Null, Value::Text)),
        None => None,
    };
    let mut sets: Vec<(&str, Value)> = Vec::new();
    let text = |v: &Option<String>| v.clone().map(Value::Text);
    for (col, val) in [
        ("name", text(&patch.name)),
        ("color", text(&patch.color)),
        ("icon", text(&patch.icon)),
        ("sort_order", patch.sort_order.map(Value::Integer)),
        (
            "path",
            patch.path.clone().map(|p| {
                if p.is_empty() {
                    Value::Null
                } else {
                    Value::Text(p)
                }
            }),
        ),
        ("description", text(&patch.description)),
        ("goal", text(&patch.goal)),
        ("priority", text(&patch.priority)),
        (
            "auto_merge",
            patch.auto_merge.map(|b| Value::Integer(i64::from(b))),
        ),
        (
            "max_workers",
            patch
                .max_workers
                .map(|m| m.map_or(Value::Null, Value::Integer)),
        ),
        (
            "auto_refill",
            patch.auto_refill.map(|b| Value::Integer(i64::from(b))),
        ),
        ("refill_min", patch.refill_min.map(Value::Integer)),
        ("launcher", text(&patch.launcher)),
        ("gh_user", gh_user),
    ] {
        if let Some(v) = val {
            sets.push((col, v));
        }
    }
    let current = get_required(conn, id)?;
    if sets.is_empty() {
        return Ok(current);
    }
    let assignments: Vec<String> = sets
        .iter()
        .enumerate()
        .map(|(i, (c, _))| format!("{c} = ?{}", i + 1))
        .collect();
    let mut values: Vec<Value> = sets.into_iter().map(|(_, v)| v).collect();
    values.push(Value::Text(id.into()));
    conn.execute(
        &format!(
            "UPDATE projects SET {} WHERE id = ?{}",
            assignments.join(", "),
            values.len()
        ),
        rusqlite::params_from_iter(values),
    )?;
    get_required(conn, id)
}

/// Archive or restore a project (the default project's guard is the caller's rule).
pub fn archive(conn: &Connection, id: &str, archived: bool) -> Result<Project> {
    require(conn, id)?;
    conn.execute(
        "UPDATE projects SET archived=?1 WHERE id=?2",
        params![i64::from(archived), id],
    )?;
    get_required(conn, id)
}

fn require(conn: &Connection, id: &str) -> Result<()> {
    get_required(conn, id).map(|_| ())
}
