//! Deciding what to do with a released worker's worktree (docs/BEHAVIOR.md, A.1.7). The
//! decisions are pure; [`act`] runs the `se` call they ask for.

use std::path::Path;

use serde_json::Value;

use super::real_path;
use crate::ext::se::{Se, is_transient};

/// Cards in these statuses are final: their worktree may be cleaned up.
pub const FINAL: [&str; 3] = ["done", "blocked", "cancelled"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Delete,
    Close,
}

fn text<'a>(item: &'a Value, key: &str) -> &'a str {
    item.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `item.is_primary`.
pub fn is_primary(item: &Value) -> bool {
    item.get("is_primary")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The se item for `worktree` (a path or a bare name) inside the project whose primary
/// checkout is `repo`.
pub fn find_item<'a>(items: &'a [Value], repo: &str, worktree: &str) -> Option<&'a Value> {
    if repo.is_empty() {
        return None;
    }
    let repo = real_path(repo);
    let projects: Vec<&str> = items
        .iter()
        .filter(|i| is_primary(i) && real_path(text(i, "path")) == repo)
        .map(|i| text(i, "project_id"))
        .collect();
    let name = super::basename(worktree);
    let real = worktree.contains('/').then(|| real_path(worktree));
    items.iter().find(|i| {
        projects.contains(&text(i, "project_id"))
            && (real.as_deref() == Some(real_path(text(i, "path")).as_str())
                || text(i, "worktree") == name)
    })
}

/// No uncommitted and no unpushed work: both counts must be exactly 0.
pub fn is_clean(item: &Value) -> bool {
    let n = |k: &str| item.pointer(&format!("/local/{k}")).and_then(Value::as_i64);
    n("uncommitted") == Some(0) && n("unpushed") == Some(0)
}

/// `item.pr.state` says merged.
pub fn item_merged(item: &Value) -> bool {
    item.pointer("/pr/state")
        .and_then(Value::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("merged"))
}

/// Delete the worktree, or close it keeping the files, and why. `merged_on_github` is only
/// asked when the item itself does not say the PR is merged.
pub fn decide(
    card_status: &str,
    item: &Value,
    merged_on_github: impl FnOnce() -> bool,
) -> (Action, String) {
    if card_status != "done" {
        return (Action::Close, format!("card {card_status}"));
    }
    if !(item_merged(item) || merged_on_github()) {
        return (Action::Close, "PR not merged".into());
    }
    if !is_clean(item) {
        return (Action::Close, "uncommitted or unpushed work".into());
    }
    (Action::Delete, String::new())
}

/// What a cleanup attempt comes to before any `se` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Settled without touching `se`: `deleted` is never one of these.
    Result(&'static str, String),
    /// Do this to the se item.
    Act {
        action: Action,
        item_id: String,
        reason: String,
    },
}

/// Evaluate a final card's worktree. `items` is the workspace list or the error reading it.
pub fn evaluate(
    worktree: &str,
    repo: &str,
    items: &Result<Vec<Value>, String>,
    card_status: &str,
    seen: Option<&str>,
    merged_on_github: impl FnOnce() -> bool,
) -> Outcome {
    let items = match items {
        Ok(i) => i,
        Err(e) => return Outcome::Result("failed", e.clone()),
    };
    if real_path(worktree) == real_path(repo) {
        return Outcome::Result("failed", "primary worktree, left alone".into());
    }
    let Some(item) = find_item(items, repo, worktree) else {
        return if worktree.contains('/') && !Path::new(worktree).exists() {
            Outcome::Result("gone", String::new())
        } else {
            Outcome::Result(
                "failed",
                "worktree not found in super.engineering for this project".into(),
            )
        };
    };
    if is_primary(item) {
        return Outcome::Result("failed", "primary worktree, left alone".into());
    }
    let (action, reason) = decide(card_status, item, merged_on_github);
    if seen == Some("closed") && action == Action::Close {
        return Outcome::Result("closed", reason);
    }
    Outcome::Act {
        action,
        item_id: text(item, "id").to_string(),
        reason,
    }
}

/// Run the `se` action. Never fails: a refused delete falls through to close, a refused
/// close is `failed`. A delete that failed on a transient `se` error is `failed` without a
/// close, so the cleanup is tried again (see `cleanup_retry`). A delete refused for a missing upstream is retried with `--force` when
/// `verify` (HEAD is the PR's head commit) says the work is on GitHub; its `Err` is why not.
pub fn act(
    se: &Se,
    action: Action,
    item_id: &str,
    mut reason: String,
    verify: impl FnOnce() -> Result<(), String>,
) -> (&'static str, String) {
    if action == Action::Delete {
        match se.worktree_delete(item_id) {
            Ok(()) => return ("deleted", String::new()),
            Err(e) if is_transient(&e) => return ("failed", format!("delete failed ({e})")),
            Err(e) => {
                reason = format!("delete refused ({e})");
                if e.to_lowercase().contains("no upstream") {
                    match verify() {
                        Ok(()) => match se.worktree_delete_force(item_id) {
                            Ok(()) => return ("deleted", String::new()),
                            Err(e2) => reason = format!("{reason}; forced delete refused ({e2})"),
                        },
                        Err(why) => reason = format!("{reason}; not forced: {why}"),
                    }
                }
            }
        }
    }
    match se.worktree_close(item_id) {
        Ok(()) => ("closed", reason),
        Err(e) => {
            let lead = if reason.is_empty() {
                String::new()
            } else {
                format!("{reason}; ")
            };
            ("failed", format!("{lead}close failed ({e})"))
        }
    }
}

#[cfg(test)]
#[path = "cleanup_tests.rs"]
mod tests;
