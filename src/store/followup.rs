//! The follow-up card of a pull request merged with review findings still open (T-561;
//! docs/BEHAVIOR.md, A.2.3): one card per PR, in the parent card's project.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;

use super::settings::review_settings;
use super::task_ops::{self, NewTask};
use super::tasks::not_found;
use super::{Result, StoreError};
use crate::domain::followup::{ACCEPTANCE, FollowUp};

/// The follow-up card `actor` already made for `pr_url` in `project`, archived ones too: a
/// card it created that links the PR (`url` link).
fn existing(conn: &Connection, project: &str, pr_url: &str, actor: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT t.id FROM tasks t JOIN task_links l ON l.task_id = t.id \
             WHERE t.project_id = ?1 AND l.type = 'url' AND l.value = ?2 \
             AND EXISTS (SELECT 1 FROM task_history h WHERE h.task_id = t.id \
                         AND h.action = 'create' AND h.actor = ?3) \
             ORDER BY t.created_at, t.id LIMIT 1",
            params![project, pr_url, actor],
            |r| r.get(0),
        )
        .optional()?)
}

/// File the open findings of `parent`'s merged PR as a new card in the parent's project, in
/// the column of the `review_followup_status` setting. The card id, and `false` when one
/// was filed before for that PR (nothing is written then).
pub fn file(
    conn: &Connection,
    parent: &str,
    req: &FollowUp,
    actor: &str,
) -> Result<(String, bool)> {
    let number = req.check().map_err(|e| StoreError::Invalid(e.0))?;
    let req = &req.filed();
    let project: String = conn
        .query_row(
            "SELECT project_id FROM tasks WHERE id = ?1",
            [parent],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| not_found(parent))?;
    if let Some(id) = existing(conn, &project, &req.pr_url, actor)? {
        return Ok((id, false));
    }
    let mut new = NewTask::new(&req.title(number, parent), &project);
    new.status = review_settings(conn)?.followup_status.into();
    // Not sized: the worker that takes it sizes it.
    new.size = String::new();
    new.description = req.description(number, parent);
    new.acceptance = ACCEPTANCE.into();
    // A `url` link, not `pr`: the worker sync and the review runner would take a `pr`
    // link as the follow-up's own PR, and that one is merged.
    new.links = vec![json!({"type": "url", "value": req.pr_url})];
    Ok((task_ops::create(conn, &new, actor)?, true))
}

#[cfg(test)]
#[path = "followup_tests.rs"]
mod tests;
