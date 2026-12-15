//! Readers of the `result` of `orca … --json` answers (Orca 1.4.305), turned into the
//! launcher types. Pure: [`super::orca::Orca`] runs the commands.

use std::collections::HashMap;

use serde_json::Value;

use super::launcher::{Agent, Created, Inventory, NamedWorktree, ProjectMeta, WorktreeItem};

fn text<'v>(v: &'v Value, key: &str) -> Option<&'v str> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn list<'v>(v: &'v Value, key: &str) -> &'v [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// `None` when `orca status` says the runtime is reachable and ready, else its state
/// (`not_running`, `stale_bootstrap`, `graph_not_ready`, …). The command answers `ok` even
/// when the app is closed.
pub fn not_ready(status: &Value) -> Option<String> {
    let runtime = status.get("runtime").unwrap_or(&Value::Null);
    let state = text(runtime, "state").unwrap_or("unknown");
    if flag(runtime, "reachable") && state == "ready" {
        None
    } else {
        Some(state.to_string())
    }
}

/// Each git repo of `orca repo list`: its path and id. A folder workspace has no worktrees.
pub fn repos(result: &Value) -> Vec<(String, String)> {
    list(result, "repos")
        .iter()
        .filter(|r| text(r, "kind").unwrap_or("git") == "git")
        .filter_map(|r| Some((text(r, "path")?.to_string(), text(r, "id")?.to_string())))
        .collect()
}

/// A row's branch without `refs/heads/`; `None` when detached.
pub fn branch(row: &Value) -> Option<String> {
    let b = text(row, "branch")?;
    let b = b.strip_prefix("refs/heads/").unwrap_or(b);
    (!b.is_empty()).then(|| b.to_string())
}

/// A worktree's name: the display name Kanbot gave it (`--name`), else its folder's name.
fn name(row: &Value, path: &str) -> String {
    text(row, "displayName")
        .map(String::from)
        .unwrap_or_else(|| path.rsplit('/').next().unwrap_or_default().to_string())
}

/// One row of `orca worktree list` with an id and an absolute path; never a bare repo.
/// The list has no git counts and no PR state, so those stay `None`.
fn item(row: &Value) -> Option<WorktreeItem> {
    let id = text(row, "id")?;
    let path = text(row, "path").filter(|p| p.starts_with('/'))?;
    if flag(row, "isBare") {
        return None;
    }
    let is_primary = flag(row, "isMainWorktree");
    Some(WorktreeItem {
        id: id.to_string(),
        project_id: text(row, "repoId").unwrap_or_default().to_string(),
        path: path.to_string(),
        worktree: if is_primary {
            String::new()
        } else {
            name(row, path)
        },
        is_primary,
        uncommitted: None,
        unpushed: None,
        pr_state: None,
    })
}

/// `Err` (`[list_truncated] …`) when a list answer says Orca held rows back: on a partial
/// `orca worktree list` a worker's worktree goes unseen, and a start creates a second one.
pub fn whole(result: &Value, key: &str) -> Result<(), String> {
    if !flag(result, "truncated") {
        return Ok(());
    }
    let shown = list(result, key).len();
    Err(match result.get("totalCount").and_then(Value::as_u64) {
        Some(total) => format!("[list_truncated] Orca listed {shown} of {total} {key}"),
        None => format!("[list_truncated] Orca listed only the first {shown} {key}"),
    })
}

/// The inventory in the results of `orca repo list` and `orca worktree list`. A repo is a
/// project: its id stands for both the project and its workspace, and a blank worktree can
/// always be created in it.
pub fn inventory(repo_list: &Value, worktree_list: &Value) -> Inventory {
    let primaries = repos(repo_list);
    let meta: HashMap<String, ProjectMeta> = primaries
        .iter()
        .map(|(_, id)| {
            let m = ProjectMeta {
                workspace_id: Some(id.clone()),
                blank_worktree_creation: Some("available".into()),
            };
            (id.clone(), m)
        })
        .collect();
    let rows = list(worktree_list, "worktrees");
    let items: Vec<WorktreeItem> = rows.iter().filter_map(item).collect();
    let named = rows
        .iter()
        .filter_map(|row| {
            let it = item(row).filter(|i| !i.is_primary)?;
            Some(NamedWorktree {
                project_id: it.project_id,
                name: it.worktree,
                path: it.path,
                branch: branch(row),
            })
        })
        .collect();
    Inventory {
        primaries,
        meta,
        items,
        named,
    }
}

/// An Orca agent state as the board reads `se`'s (see `crate::autopilot::plan::worker_state`):
/// `done` (its turn ended) is `idle`; `blocked` and `waiting` (it needs a person) read as an
/// approval wait. Anything else is kept.
pub fn state(orca: &str) -> String {
    match orca {
        "done" => "idle".into(),
        "blocked" | "waiting" => "waiting for approval".into(),
        other => other.into(),
    }
}

/// An agent of `orca agent list`, whether it runs in a terminal (Orca cannot send it a
/// message) rather than as a chat, and the leaf id of its pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrcaAgent {
    pub agent: Agent,
    pub terminal: bool,
    /// The leaf of its `paneKey` (`<tabId>:<leafId>`), a UUID that also names its terminal
    /// in `orca terminal list` ([`terminals`]).
    pub leaf: Option<String>,
}

/// The leaf id of a `paneKey` `<tabId>:<leafId>`.
fn leaf(pane_key: &str) -> Option<String> {
    let (tab, leaf) = pane_key.split_once(':')?;
    (!tab.is_empty() && !leaf.is_empty() && !leaf.contains(':')).then(|| leaf.to_string())
}

/// A terminal of `orca terminal list`: its handle and the pane leaves that name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRow {
    pub handle: String,
    /// Its `leafId`, and the leaf of its `recordedPaneKey`: an orphaned PTY is listed with
    /// `leafId: "pty:<ptyId>"` and keeps the pane key its agent reported in that field.
    pub leaves: Vec<String>,
}

impl TerminalRow {
    /// Whether the pane leaf `leaf` names this terminal.
    pub fn at(&self, leaf: &str) -> bool {
        self.leaves.iter().any(|l| l == leaf)
    }
}

/// The terminals of an `orca terminal list` result that have a handle.
pub fn terminals(result: &Value) -> Vec<TerminalRow> {
    list(result, "terminals")
        .iter()
        .filter_map(|t| {
            let handle = text(t, "handle")?.to_string();
            let leaves = text(t, "leafId")
                .map(String::from)
                .into_iter()
                .chain(text(t, "recordedPaneKey").and_then(leaf))
                .collect();
            Some(TerminalRow { handle, leaves })
        })
        .collect()
}

/// The agents of an `orca agent list` result. The id is the raw `orcaSessionId`, missing
/// for a terminal agent until it first reports to Orca.
pub fn agents(result: &Value) -> Vec<OrcaAgent> {
    list(result, "agents")
        .iter()
        .map(|a| OrcaAgent {
            agent: Agent {
                state: state(text(a, "state").unwrap_or_default()),
                stable_target_id: text(a, "orcaSessionId").map(String::from),
                provider_key: text(a, "agent").map(String::from),
                label: text(a, "title").map(String::from),
            },
            terminal: text(a, "kind") == Some("terminal"),
            leaf: text(a, "paneKey").and_then(leaf),
        })
        .collect()
}

/// The newest message of an `orca agent read` result, when the agent wrote it.
pub fn last_text(result: &Value) -> Option<String> {
    let last = list(result, "entries")
        .iter()
        .rfind(|e| text(e, "kind") == Some("message"))?;
    (text(last, "role") == Some("assistant"))
        .then(|| text(last, "text").map(String::from))
        .flatten()
}

/// The new worktree's path in an `orca worktree create` result.
pub fn created_worktree(result: &Value) -> Created {
    Created {
        path: result
            .get("worktree")
            .and_then(|w| text(w, "path"))
            .filter(|p| p.starts_with('/'))
            .map(String::from),
        target: None,
    }
}

/// An `orca agent launch` result: the worktree path (after `::` in `worktreeId`) and, for a
/// chat, its session id. A terminal agent has none until it reports, so the sync finds it.
pub fn launched(result: &Value) -> Created {
    let outcome = result.get("outcome").unwrap_or(&Value::Null);
    let target = (text(outcome, "kind") == Some("structured"))
        .then(|| text(outcome, "sessionId").map(String::from))
        .flatten();
    let path = text(result, "worktreeId")
        .and_then(|id| id.split_once("::"))
        .map(|(_, p)| p.split("::").next().unwrap_or(p))
        .filter(|p| p.starts_with('/'))
        .map(String::from);
    Created { path, target }
}

/// The model ids of an `orca agent models` result.
pub fn models(result: &Value) -> Vec<String> {
    list(result, "models")
        .iter()
        .filter_map(|m| text(m, "id").map(String::from))
        .collect()
}

/// Whether an `orca worktree rm` result says the worktree is gone: `[<code>] <why>` when the
/// removal still runs on the host, or a checkout was kept at the path.
pub fn removed(result: &Value) -> Result<(), String> {
    if flag(result, "removed") {
        return Ok(());
    }
    if flag(result, "removing") {
        return Err("[worktree_removal_in_progress] the removal still runs in Orca".into());
    }
    let why = text(result, "warning").unwrap_or("Orca kept the worktree");
    Err(format!("[worktree_not_removed] {why}"))
}

#[cfg(test)]
#[path = "orca_parse_tests.rs"]
mod tests;
