//! Deciding what to do with a released worker's worktree (docs/BEHAVIOR.md, A.1.7). The
//! decisions are pure; [`act`] runs the `se` call they ask for.

use std::path::Path;

use super::real_path;
use crate::ext::launcher::{Launcher, WorktreeItem};
use crate::ext::se::is_transient;

/// Cards in these statuses are final: their worktree may be cleaned up.
pub const FINAL: [&str; 3] = ["done", "blocked", "cancelled"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Delete,
    Close,
}

/// The launcher's item for `worktree` (a path or a bare name) inside the project whose
/// primary checkout is `repo`.
pub fn find_item<'a>(
    items: &'a [WorktreeItem],
    repo: &str,
    worktree: &str,
) -> Option<&'a WorktreeItem> {
    if repo.is_empty() {
        return None;
    }
    let repo = real_path(repo);
    let projects: Vec<&str> = items
        .iter()
        .filter(|i| i.is_primary && real_path(&i.path) == repo)
        .map(|i| i.project_id.as_str())
        .collect();
    let name = super::basename(worktree);
    let real = worktree.contains('/').then(|| real_path(worktree));
    items.iter().find(|i| {
        projects.contains(&i.project_id.as_str())
            && (real.as_deref() == Some(real_path(&i.path).as_str()) || i.worktree == name)
    })
}

/// No uncommitted and no unpushed work: both counts must be exactly 0.
pub fn is_clean(item: &WorktreeItem) -> bool {
    item.uncommitted == Some(0) && item.unpushed == Some(0)
}

/// The item's PR state says merged.
pub fn item_merged(item: &WorktreeItem) -> bool {
    item.pr_state
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("merged"))
}

/// Delete the worktree, or close it keeping the files, and why. `merged_on_github` is only
/// asked when the item itself does not say the PR is merged.
pub fn decide(
    card_status: &str,
    item: &WorktreeItem,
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

/// Evaluate a final card's worktree. `items` is the launcher's list (`app` names it in the
/// reason) or the error reading it.
pub fn evaluate(
    app: &str,
    worktree: &str,
    repo: &str,
    items: &Result<Vec<WorktreeItem>, String>,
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
                format!("worktree not found in {app} for this project"),
            )
        };
    };
    if item.is_primary {
        return Outcome::Result("failed", "primary worktree, left alone".into());
    }
    let (action, reason) = decide(card_status, item, merged_on_github);
    if seen == Some("closed") && action == Action::Close {
        return Outcome::Result("closed", reason);
    }
    Outcome::Act {
        action,
        item_id: item.id.clone(),
        reason,
    }
}

/// Run the `se` action. Never fails: a refused delete falls through to close, a refused
/// close is `failed`. A delete that failed on a transient `se` error is `failed` without a
/// close, so the cleanup is tried again (see `cleanup_retry`). A delete refused for a missing
/// upstream is retried with `--force` when `verify` (HEAD is the PR's head commit) says the
/// work is on GitHub; its `Err` is why not.
pub fn act(
    se: &dyn Launcher,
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
