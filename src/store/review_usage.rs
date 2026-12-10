//! The `review_usage` table: one row per claude call of the review runner, with its tokens
//! and cost (docs/BEHAVIOR.md, A.2.4 and A.3.3). Additive v14 table: an older server ignores
//! it, and deleting a card removes its rows.

use rusqlite::{Connection, Row, Transaction, params};
use serde::Serialize;

use super::tasks::require_exists;
use super::{Result, StoreError};
use crate::domain::review_usage::ReviewCall;

/// The sums over some calls, as the card and the stats page show them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Totals {
    pub calls: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_creation_tokens: i64,
    /// The sum of the costs claude reported; `None` when no call reported one.
    pub cost_usd: Option<f64>,
}

/// One card's sums, for the stats page.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardTotals {
    pub id: String,
    pub title: String,
    pub project_id: String,
    #[serde(flatten)]
    pub totals: Totals,
}

const SUMS: &str = "COUNT(*), COALESCE(SUM(u.input_tokens), 0), \
    COALESCE(SUM(u.output_tokens), 0), COALESCE(SUM(u.cache_read_tokens), 0), \
    COALESCE(SUM(u.cache_creation_tokens), 0), SUM(u.cost_usd)";

fn totals_at(r: &Row, first: usize) -> rusqlite::Result<Totals> {
    Ok(Totals {
        calls: r.get(first)?,
        input_tokens: r.get(first + 1)?,
        output_tokens: r.get(first + 2)?,
        cache_read_tokens: r.get(first + 3)?,
        cache_creation_tokens: r.get(first + 4)?,
        cost_usd: r.get(first + 5)?,
    })
}

/// Store one call on card `task_id` at `ts`. 404 for an unknown card, 400 for a bad call.
pub fn insert(tx: &Transaction, task_id: &str, call: &ReviewCall, ts: &str) -> Result<()> {
    require_exists(tx, task_id)?;
    call.validate().map_err(|e| StoreError::Invalid(e.0))?;
    tx.execute(
        "INSERT INTO review_usage (task_id, ts, kind, round, model, input_tokens, \
         output_tokens, cache_read_tokens, cache_creation_tokens, cost_usd, num_turns) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            task_id,
            ts,
            call.kind,
            call.round,
            call.model,
            call.input_tokens,
            call.output_tokens,
            call.cache_read_tokens,
            call.cache_creation_tokens,
            call.cost_usd,
            call.num_turns,
        ],
    )?;
    Ok(())
}

/// Every call of the card summed; `None` when it has none.
pub fn card_totals(conn: &Connection, task_id: &str) -> Result<Option<Totals>> {
    let t = conn.query_row(
        &format!("SELECT {SUMS} FROM review_usage u WHERE u.task_id = ?1"),
        [task_id],
        |r| totals_at(r, 0),
    )?;
    Ok((t.calls > 0).then_some(t))
}

/// The cards with calls at or after `since`, of `project` when given: highest cost first,
/// then most tokens; at most `limit`.
pub fn top_cards(
    conn: &Connection,
    since: &str,
    project: Option<&str>,
    limit: usize,
) -> Result<Vec<CardTotals>> {
    let mut st = conn.prepare(&format!(
        "SELECT t.id, t.title, t.project_id, {SUMS} FROM review_usage u \
         JOIN tasks t ON t.id = u.task_id \
         WHERE u.ts >= ?1 AND (?2 IS NULL OR t.project_id = ?2) \
         GROUP BY t.id \
         ORDER BY COALESCE(SUM(u.cost_usd), 0) DESC, \
           SUM(u.input_tokens + u.output_tokens + u.cache_read_tokens + u.cache_creation_tokens) DESC, \
           t.id \
         LIMIT ?3"
    ))?;
    let rows = st
        .query_map(params![since, project, limit as i64], |r| {
            Ok(CardTotals {
                id: r.get(0)?,
                title: r.get(1)?,
                project_id: r.get(2)?,
                totals: totals_at(r, 3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

#[cfg(test)]
#[path = "review_usage_tests.rs"]
mod tests;
