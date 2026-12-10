//! `kanbot doctor` and `kanbot vacuum` (docs/BEHAVIOR.md, B.1.11).
//!
//! `doctor` is a read-only health report. Its `fix` texts are guidance only: Kanbot has
//! no automatic repair commands.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::config::expand_home;
use crate::domain::pyrepr::repr_str;
use crate::domain::time::parse_iso;
use crate::ext::cmd::{Cmd, SystemCmd};
use crate::store::{OpenMode, Store, StoreError};

#[path = "maintenance_stale.rs"]
pub mod stale;

/// Identical automation rows closer together than this are spam.
const SPAM_WINDOW_SECS: i64 = 5 * 60;

#[derive(Debug, thiserror::Error)]
pub enum MaintenanceError {
    #[error("database not found: {}", .0.display())]
    NotFound(PathBuf),
    #[error(transparent)]
    Store(#[from] StoreError),
}

type Result<T> = std::result::Result<T, MaintenanceError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub id: String,
    pub what: String,
    pub fix: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DoctorReport {
    pub db: String,
    pub size_mb: f64,
    pub schema_version: String,
    pub rows: Map<String, Value>,
    pub largest_histories: Map<String, Value>,
    pub problems: Vec<Problem>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct VacuumReport {
    pub before_mb: f64,
    pub after_mb: f64,
}

/// Open through the store first, so an older database is migrated before it is read.
fn open(db: &Path) -> Result<Store> {
    if !db.exists() {
        return Err(MaintenanceError::NotFound(db.to_path_buf()));
    }
    Ok(Store::open(db, OpenMode::Existing)?)
}

/// The health report. `home` expands `~` in the `KANBAN_DB` of `.mcp.json` files.
pub fn doctor(db: &Path, home: Option<&Path>) -> Result<DoctorReport> {
    doctor_with(db, home, &SystemCmd, Utc::now())
}

/// [`doctor`] with the command runner (only `ps` is run) and the time given.
pub fn doctor_with(
    db: &Path,
    home: Option<&Path>,
    cmd: &dyn Cmd,
    now: DateTime<Utc>,
) -> Result<DoctorReport> {
    let store = open(db)?;
    let wal = PathBuf::from(format!("{}-wal", db.display()));
    let size = file_size(db) + file_size(&wal);
    let mut report = store.read(|c| {
        let schema_version: String = c.query_row(
            "SELECT value FROM meta WHERE key='schema_version'",
            [],
            |r| r.get(0),
        )?;
        let mut rows = Map::new();
        for t in [
            "projects",
            "tasks",
            "task_history",
            "task_links",
            "task_blockers",
        ] {
            let n: i64 = c.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))?;
            rows.insert(t.into(), n.into());
        }
        let mut largest_histories = Map::new();
        let mut st = c.prepare(
            "SELECT task_id, COUNT(*) AS n FROM task_history GROUP BY task_id \
             ORDER BY n DESC LIMIT 5",
        )?;
        for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (task, n) = row?;
            largest_histories.insert(task, n.into());
        }
        let mut problems = Vec::new();
        problems.extend(history_spam(c)?);
        problems.extend(done_as_cancelled(c)?);
        problems.extend(orphan_tasks(c)?);
        Ok(DoctorReport {
            db: db.display().to_string(),
            size_mb: round1(size as f64 / 1_048_576.0),
            schema_version,
            rows,
            largest_histories,
            problems,
            notes: Vec::new(),
        })
    })?;
    report.problems.extend(stale::problems(&store, cmd, now)?);
    let projects: Vec<(String, String)> = store.read(|c| {
        let mut st = c.prepare(
            "SELECT id, path FROM projects WHERE archived = 0 AND path IS NOT NULL AND path != '' \
             ORDER BY rowid",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })?;
    for (id, path) in projects {
        let dir = Path::new(&path);
        let mcp = dir.join(".mcp.json");
        if !dir.exists() {
            report
                .notes
                .push(format!("project '{id}': path does not exist: {path}"));
        } else if !mcp.exists() {
            report.notes.push(format!(
                "project '{id}': no .mcp.json in {path} — agents there have no kanban tools \
                 (kanbot connect {} --project {id})",
                shell_quote(&path)
            ));
        } else if let Some(p) = mcp_db_mismatch(&mcp, db, &id, home) {
            report.problems.push(p);
        }
    }
    Ok(report)
}

/// Checkpoint the WAL, `VACUUM`, checkpoint again; sizes of the main file before and
/// after. Stop the server first.
pub fn vacuum(db: &Path) -> Result<VacuumReport> {
    let store = open(db)?;
    let before = file_size(db);
    store.read(|c| {
        checkpoint(c)?;
        c.execute_batch("VACUUM")?;
        checkpoint(c)
    })?;
    Ok(VacuumReport {
        before_mb: round1(before as f64 / 1_048_576.0),
        after_mb: round1(file_size(db) as f64 / 1_048_576.0),
    })
}

fn checkpoint(c: &Connection) -> crate::store::Result<()> {
    c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    Ok(())
}

/// Repeated automation `update`/`comment` rows: same action and comment as an earlier
/// row of the same card less than 5 minutes before, with only automation in between.
pub(crate) fn repeated_rows(c: &Connection) -> crate::store::Result<Vec<(i64, String)>> {
    let mut st = c.prepare(
        "SELECT id, task_id, ts, actor, action, comment FROM task_history ORDER BY task_id, id",
    )?;
    let mut rows = st.query([])?;
    let mut out = Vec::new();
    let mut cur_task: Option<String> = None;
    let mut last: HashMap<(String, Option<String>), DateTime<Utc>> = HashMap::new();
    while let Some(r) = rows.next()? {
        let (id, task): (i64, String) = (r.get(0)?, r.get(1)?);
        let (ts, actor, action): (String, String, String) = (r.get(2)?, r.get(3)?, r.get(4)?);
        let comment: Option<String> = r.get(5)?;
        if cur_task.as_deref() != Some(task.as_str()) {
            cur_task = Some(task.clone());
            last.clear();
        }
        // Anything but the automation's own update/comment ends the run.
        if actor != "automation" || !matches!(action.as_str(), "update" | "comment") {
            last.clear();
            continue;
        }
        let Some(ts) = parse_iso(&ts) else { continue };
        let key = (action, comment);
        if let Some(prev) = last.get(&key) {
            let gap = (ts - *prev).num_seconds();
            if (0..=SPAM_WINDOW_SECS).contains(&gap) {
                out.push((id, task));
            }
        }
        last.insert(key, ts);
    }
    Ok(out)
}

fn history_spam(c: &Connection) -> crate::store::Result<Option<Problem>> {
    let rows = repeated_rows(c)?;
    if rows.is_empty() {
        return Ok(None);
    }
    let worst: Vec<String> = most_common(rows.iter().map(|(_, t)| t.as_str()), 5)
        .into_iter()
        .map(|(t, n)| format!("{t} ×{}", thousands(n)))
        .collect();
    Ok(Some(Problem {
        id: "history-spam".into(),
        what: format!(
            "{} repeated automation history rows ({})",
            thousands(rows.len()),
            worst.join(", ")
        ),
        fix: "the rows come from an old agent-kanban rule engine: delete them with \
              agent-kanban's `python -m kanban_store.maintenance dedupe-history --apply`, \
              then run `kanbot vacuum`"
            .into(),
    }))
}

fn done_as_cancelled(c: &Connection) -> crate::store::Result<Option<Problem>> {
    let mut st = c.prepare(
        "SELECT t.project_id FROM tasks t
         JOIN task_history h ON h.id = (
             SELECT MAX(id) FROM task_history WHERE task_id = t.id AND action = 'move')
         WHERE t.status = 'cancelled' AND h.actor = 'automation'
           AND h.from_status = 'done' AND h.to_status = 'cancelled'
         ORDER BY t.id",
    )?;
    let projects: Vec<String> = st
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if projects.is_empty() {
        return Ok(None);
    }
    let by_project: Vec<String> = count_in_order(projects.iter().map(String::as_str))
        .into_iter()
        .map(|(p, n)| format!("{}: {n}", repr_str(p)))
        .collect();
    Ok(Some(Problem {
        id: "done-as-cancelled".into(),
        what: format!(
            "{} done tasks were relabelled 'cancelled' by an auto-archive rule ({{{}}})",
            projects.len(),
            by_project.join(", ")
        ),
        fix: "move these cards back to done and archive them (the status stays done, the \
              card is hidden from the board)"
            .into(),
    }))
}

fn orphan_tasks(c: &Connection) -> crate::store::Result<Option<Problem>> {
    let n: i64 = c.query_row(
        "SELECT COUNT(*) FROM tasks WHERE project_id NOT IN (SELECT id FROM projects)",
        [],
        |r| r.get(0),
    )?;
    Ok((n > 0).then(|| Problem {
        id: "orphan-tasks".into(),
        what: format!("{n} tasks belong to a project that does not exist"),
        fix: "create the project (POST /api/projects) or move the tasks".into(),
    }))
}

/// A Kanban MCP server in `.mcp.json` whose `KANBAN_DB` is another database.
fn mcp_db_mismatch(mcp: &Path, db: &Path, project: &str, home: Option<&Path>) -> Option<Problem> {
    let text = std::fs::read_to_string(mcp).ok()?;
    let doc: Value = serde_json::from_str(&text).ok()?;
    let servers = doc.get("mcpServers")?.as_object()?;
    for (name, cfg) in servers {
        if !is_kanban_server(cfg) {
            continue;
        }
        let Some(env_db) = cfg.pointer("/env/KANBAN_DB").and_then(Value::as_str) else {
            continue;
        };
        if env_db.is_empty() || resolve(&expand_home(env_db, home)) == resolve(db) {
            continue;
        }
        let dir = mcp.parent().unwrap_or(Path::new("."));
        return Some(Problem {
            id: "mcp-db-mismatch".into(),
            what: format!(
                "{}: server '{name}' uses KANBAN_DB={env_db}, not this database",
                mcp.display()
            ),
            fix: format!(
                "kanbot connect {} --project {project} --db {}",
                shell_quote(&dir.display().to_string()),
                shell_quote(&db.display().to_string())
            ),
        });
    }
    None
}

/// An agent-kanban entry (args mention `kanban_mcp`) or a Kanbot one (`kanbot mcp`).
fn is_kanban_server(cfg: &Value) -> bool {
    let Some(obj) = cfg.as_object() else {
        return false;
    };
    let args: Vec<String> = obj
        .get("args")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if args.join(" ").contains("kanban_mcp") {
        return true;
    }
    let command = obj.get("command").and_then(Value::as_str).unwrap_or("");
    Path::new(command)
        .file_name()
        .is_some_and(|n| n == "kanbot")
        && args.iter().any(|a| a == "mcp")
}

/// Absolute path with symlinks resolved as far as the path exists.
fn resolve(p: &Path) -> PathBuf {
    if let Ok(real) = p.canonicalize() {
        return real;
    }
    match (p.parent(), p.file_name()) {
        (Some(dir), Some(name)) if !dir.as_os_str().is_empty() => resolve(dir).join(name),
        _ => std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()),
    }
}

/// POSIX shell quoting, like Python's `shlex.quote`.
pub fn shell_quote(s: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c);
    if !s.is_empty() && s.chars().all(safe) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

fn file_size(p: &Path) -> u64 {
    std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// `1234567` -> `1,234,567`.
// `is_multiple_of` needs a newer Rust than the 1.88 minimum.
#[allow(clippy::manual_is_multiple_of)]
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Counts per item, in order of first appearance.
fn count_in_order<'a>(items: impl Iterator<Item = &'a str>) -> Vec<(&'a str, usize)> {
    let mut out: Vec<(&str, usize)> = Vec::new();
    for item in items {
        match out.iter_mut().find(|(k, _)| *k == item) {
            Some((_, n)) => *n += 1,
            None => out.push((item, 1)),
        }
    }
    out
}

/// The `n` most frequent items; ties keep the order of first appearance.
fn most_common<'a>(items: impl Iterator<Item = &'a str>, n: usize) -> Vec<(&'a str, usize)> {
    let mut counts = count_in_order(items);
    counts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    counts.truncate(n);
    counts
}

#[cfg(test)]
#[path = "maintenance_tests.rs"]
mod tests;
