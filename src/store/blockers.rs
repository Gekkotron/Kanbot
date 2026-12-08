//! The `task_blockers` table: internal blockers between cards. Informational only: they
//! never change a card's status (docs/BEHAVIOR.md, B.1.5).

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

use super::history;
use super::tasks::{exists, require_exists};
use super::{Result, StoreError};
use crate::domain::time::now_iso;

fn blockers_of(conn: &Connection, task_id: &str) -> Result<Vec<String>> {
    let mut st =
        conn.prepare("SELECT blocker_id FROM task_blockers WHERE task_id=?1 ORDER BY blocker_id")?;
    let rows = st.query_map([task_id], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Blocker ids of several cards, each list sorted.
pub fn for_tasks(conn: &Connection, ids: &[String]) -> Result<HashMap<String, Vec<String>>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(",");
        let mut st = conn.prepare(&format!(
            "SELECT task_id, blocker_id FROM task_blockers WHERE task_id IN ({marks}) \
             ORDER BY blocker_id"
        ))?;
        let rows = st.query_map(rusqlite::params_from_iter(chunk), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (t, b) = row?;
            out.entry(t).or_default().push(b);
        }
    }
    Ok(out)
}

/// A path back to `task_id` through the existing blocker edges, if `new` would close one.
fn find_cycle(conn: &Connection, task_id: &str, new: &[String]) -> Result<Option<Vec<String>>> {
    let mut stack: Vec<(String, Vec<String>)> = new
        .iter()
        .map(|b| (b.clone(), vec![task_id.to_string(), b.clone()]))
        .collect();
    let mut seen = HashSet::new();
    while let Some((node, path)) = stack.pop() {
        if node == task_id {
            return Ok(Some(path));
        }
        if !seen.insert(node.clone()) {
            continue;
        }
        for b in blockers_of(conn, &node)? {
            let mut next = path.clone();
            next.push(b.clone());
            stack.push((b, next));
        }
    }
    Ok(None)
}

/// Replace a card's blockers; returns the stored list in the given order. Refuses unknown
/// ids, the card itself and cycles. An unchanged set writes nothing.
pub fn set(
    conn: &Connection,
    task_id: &str,
    blocker_ids: &[String],
    actor: &str,
) -> Result<Vec<String>> {
    let mut wanted: Vec<String> = Vec::new();
    for b in blocker_ids {
        let b = b.trim();
        if !b.is_empty() && !wanted.iter().any(|w| w == b) {
            wanted.push(b.to_string());
        }
    }
    require_exists(conn, task_id)?;
    if wanted.iter().any(|w| w == task_id) {
        return Err(StoreError::Invalid(format!(
            "{task_id} cannot block itself"
        )));
    }
    let mut unknown = Vec::new();
    for b in &wanted {
        if !exists(conn, b)? {
            unknown.push(b.as_str());
        }
    }
    if !unknown.is_empty() {
        return Err(StoreError::Invalid(format!(
            "unknown blocker task(s): {}",
            unknown.join(", ")
        )));
    }
    if let Some(cycle) = find_cycle(conn, task_id, &wanted)? {
        return Err(StoreError::Invalid(format!(
            "blockers would create a cycle: {}",
            cycle.join(" → ")
        )));
    }
    let mut sorted = wanted.clone();
    sorted.sort();
    if blockers_of(conn, task_id)? == sorted {
        return Ok(wanted);
    }
    conn.execute("DELETE FROM task_blockers WHERE task_id=?1", [task_id])?;
    for b in &wanted {
        conn.execute(
            "INSERT INTO task_blockers (task_id, blocker_id) VALUES (?1, ?2)",
            [task_id, b],
        )?;
    }
    let comment = format!(
        "blockers: {}",
        if wanted.is_empty() {
            "—".to_string()
        } else {
            wanted.join(", ")
        }
    );
    history::insert(
        conn,
        task_id,
        &now_iso(),
        actor,
        "update",
        (None, None),
        Some(&comment),
    )?;
    Ok(wanted)
}
