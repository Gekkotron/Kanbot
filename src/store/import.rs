//! One-time import of an agent-kanban install's JSON worker files (docs/BEHAVIOR.md,
//! A.1.5): `<data dir>/*-main-agent-state.json` into `workers`, then `sync-state.json`
//! into `worker_sync`.
//!
//! It runs only while `workers` is empty, inside one write transaction, so it is
//! idempotent and two processes cannot both import. The files are only read: they stay
//! as they are, which keeps a rollback to the old server possible.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use serde_json::{Map, Value};

use super::worker_sync::{self, SyncMemo};
use super::workers::{self, NewWorker};
use super::{Result, Store};
use crate::domain::time::{normalize_iso, now_iso};
use crate::domain::worker::WorkerState;

const SLOT_SUFFIX: &str = "-main-agent-state.json";
const MEMO_FILE: &str = "sync-state.json";

/// What one import call did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// False when there was nothing to do: no worker files, or `workers` not empty.
    pub ran: bool,
    pub workers: usize,
    pub memos: usize,
    /// One line per file or entry left out, with the reason.
    pub skipped: Vec<String>,
}

/// Import the JSON worker files found in `data_dir`, if `workers` is still empty.
pub fn import_json_state(store: &Store, data_dir: &Path) -> Result<ImportReport> {
    let mut report = ImportReport::default();
    let slot_files = slot_files(data_dir)?;
    if slot_files.is_empty() {
        return Ok(report);
    }
    let slots: Vec<(PathBuf, Map<String, Value>)> = slot_files
        .into_iter()
        .filter_map(|p| match read_object(&p) {
            Ok(obj) => Some((p, obj)),
            Err(why) => {
                report.skipped.push(format!("{}: {why}", p.display()));
                None
            }
        })
        .collect();
    let memo_path = data_dir.join(MEMO_FILE);
    let memos = if memo_path.exists() {
        read_object(&memo_path).unwrap_or_else(|why| {
            report
                .skipped
                .push(format!("{}: {why}", memo_path.display()));
            Map::new()
        })
    } else {
        Map::new()
    };

    let report = store.write(|tx| {
        if workers::count(tx)? > 0 {
            return Ok(ImportReport::default());
        }
        report.ran = true;
        for (path, entries) in &slots {
            for (card, entry) in entries {
                match worker_row(tx, card, entry)? {
                    Ok(Some(row)) => {
                        workers::insert(tx, &row)?;
                        report.workers += 1;
                    }
                    Ok(None) => {}
                    Err(why) => report
                        .skipped
                        .push(format!("{} {card}: {why}", path.display())),
                }
            }
        }
        for (card, entry) in &memos {
            if project_of(tx, card)?.is_none() {
                report
                    .skipped
                    .push(format!("{MEMO_FILE} {card}: no such card"));
                continue;
            }
            let Some(memo) = memo_row(card, entry) else {
                continue;
            };
            if worker_sync::insert_if_absent(tx, &memo)? {
                report.memos += 1;
            }
        }
        Ok(report)
    })?;
    if report.ran {
        tracing::info!(
            workers = report.workers,
            memos = report.memos,
            skipped = report.skipped.len(),
            "imported the JSON worker files from {}",
            data_dir.display()
        );
        for line in &report.skipped {
            tracing::warn!("import skipped {line}");
        }
    }
    Ok(report)
}

/// `<dir>/*-main-agent-state.json`, sorted by name.
fn slot_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for entry in entries {
        let path = entry?.path();
        let is_slot = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(SLOT_SUFFIX) && n.len() > SLOT_SUFFIX.len());
        if is_slot && path.is_file() {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

fn read_object(path: &Path) -> Result<Map<String, Value>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err("not a JSON object".into()),
        Err(e) => Err(format!("not valid JSON: {e}")),
    }
}

/// The row for one slot entry: `Ok(None)` for an entry without a worktree (never
/// started), `Err` with a reason for one that cannot be imported.
fn worker_row(
    conn: &Connection,
    card: &str,
    entry: &Value,
) -> Result<std::result::Result<Option<NewWorker>, String>> {
    let Value::Object(e) = entry else {
        return Ok(Ok(None));
    };
    let Some(worktree) = text(e, "worktree") else {
        return Ok(Ok(None));
    };
    let Some(project_id) = project_of(conn, card)? else {
        return Ok(Err("no such card".into()));
    };
    let state = match text(e, "state") {
        None => WorkerState::Running,
        Some(s) => match WorkerState::parse(&s) {
            Ok(w) => w,
            Err(err) => return Ok(Err(err.0)),
        },
    };
    Ok(Ok(Some(NewWorker {
        task_id: card.to_string(),
        project_id,
        label: text(e, "label").unwrap_or_else(|| card.to_string()),
        worktree: Some(worktree),
        branch: text(e, "branch"),
        target: text(e, "target"),
        pr: text(e, "pr"),
        state,
        started: time(e, "started").unwrap_or_else(now_iso),
        ended: time(e, "ended"),
        released_by: text(e, "released_by"),
        worktree_cleanup: text(e, "worktree_cleanup"),
        cleanup_checked: time(e, "cleanup_checked"),
    })))
}

fn memo_row(card: &str, entry: &Value) -> Option<SyncMemo> {
    let Value::Object(e) = entry else {
        return None;
    };
    let q_key = match e.get("q_key") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(other) => Some(other.to_string()),
    };
    Some(SyncMemo {
        task_id: card.to_string(),
        pushed: text(e, "pushed"),
        pushed_at: time(e, "pushed_at"),
        q_key,
        q_at: time(e, "q_at"),
        relayed: e
            .get("relayed")
            .and_then(Value::as_array)
            .map(|ids| ids.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default(),
        delivered: e.get("delivered").and_then(Value::as_bool).unwrap_or(false),
        last_state: text(e, "last_state"),
        pr_url: text(e, "pr_url"),
        pr_number: e.get("pr_number").and_then(Value::as_i64),
        ci: text(e, "ci"),
        resumed: None,
        pr_denied: None,
        waiting: Vec::new(),
        waiting_note: None,
    })
}

fn project_of(conn: &Connection, card: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT project_id FROM tasks WHERE id=?1", [card], |r| {
            r.get(0)
        })
        .optional()?)
}

/// A non-empty string field.
fn text(e: &Map<String, Value>, key: &str) -> Option<String> {
    e.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// A time field, rewritten from `...Z` to the stored `+00:00` format; dropped when it
/// does not parse.
fn time(e: &Map<String, Value>, key: &str) -> Option<String> {
    text(e, key).and_then(|s| normalize_iso(&s))
}

#[cfg(test)]
#[path = "import_tests.rs"]
mod tests;
