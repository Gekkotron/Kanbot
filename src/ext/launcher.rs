//! The app that runs the workers' worktrees and agents (docs/superpowers/specs/
//! 2026-12-11-orca-launcher-design.md). The autopilot asks a [`Launcher`] and reads only the
//! types here; each backend turns its own answers into them: super.engineering
//! (`super::se::Se`, the default) and Orca (`super::orca::Orca`), picked per project.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use super::se_agent::pick_agent;
use crate::domain::provider::Provider;

/// One agent running in a worktree.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Agent {
    pub state: String,
    pub stable_target_id: Option<String>,
    pub provider_key: Option<String>,
    /// The tab label, e.g. `T-12 Add the thing`.
    pub label: Option<String>,
}

/// What the launcher says about one of its projects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectMeta {
    /// The workspace that holds the project.
    pub workspace_id: Option<String>,
    /// Whether a blank worktree can be created there (`available`), when the launcher says.
    pub blank_worktree_creation: Option<String>,
}

/// A worktree the launcher lists: what the cleanup decides on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeItem {
    pub id: String,
    pub project_id: String,
    pub path: String,
    /// The worktree name (empty for a primary checkout).
    pub worktree: String,
    pub is_primary: bool,
    pub uncommitted: Option<i64>,
    pub unpushed: Option<i64>,
    /// The state of the worktree's PR, as the launcher spells it.
    pub pr_state: Option<String>,
}

/// A worktree found by project and name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundWorktree {
    pub path: String,
    pub branch: Option<String>,
}

/// A named worktree of a project: what a start looks up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NamedWorktree {
    pub project_id: String,
    pub name: String,
    pub path: String,
    pub branch: Option<String>,
}

/// Everything the launcher lists, read once per pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory {
    /// Each primary checkout's path and its project id, in the launcher's order.
    pub primaries: Vec<(String, String)>,
    /// `project_id` -> its metadata.
    pub meta: HashMap<String, ProjectMeta>,
    /// The worktrees with an id, for the cleanup.
    pub items: Vec<WorktreeItem>,
    /// The named worktrees with an absolute path, for a start.
    pub named: Vec<NamedWorktree>,
}

impl Inventory {
    /// `real(path)` of each primary checkout -> its project id (a later entry wins).
    pub fn primary_projects(&self, real: impl Fn(&str) -> String) -> HashMap<String, String> {
        self.primaries
            .iter()
            .map(|(path, project)| (real(path), project.clone()))
            .collect()
    }

    /// The worktree `name` of `project_id`.
    pub fn find_worktree(&self, project_id: &str, name: &str) -> Option<FoundWorktree> {
        self.named
            .iter()
            .find(|n| n.project_id == project_id && n.name == name)
            .map(|n| FoundWorktree {
                path: n.path.clone(),
                branch: n.branch.clone(),
            })
    }
}

/// What a create or a launch answered: the worktree path and the agent's target, when said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Created {
    pub path: Option<String>,
    pub target: Option<String>,
}

/// The app that creates worktrees and runs agents in them. Errors are the backend's text;
/// `super::se::{is_refusal, is_transient, is_unreachable, is_timeout}` classify them (an
/// `orca …` text through `super::orca_errors`).
pub trait Launcher {
    /// The app's name, for messages.
    fn name(&self) -> &'static str;
    /// Fails unless the app answers.
    fn probe(&self, root: &Path) -> Result<(), String>;
    /// After an unreachable error: whether the app itself is down.
    fn still_down(&self, root: &Path) -> bool;
    /// Every agent in `worktree`; `None` when the app has no such worktree.
    fn agents(&self, worktree: &str) -> Result<Option<Vec<Agent>>, String>;
    /// The worker of `provider` in `worktree` (see [`pick_agent`]); `None` when there is no
    /// worktree.
    fn agent(
        &self,
        worktree: &str,
        target: Option<&str>,
        label: Option<&str>,
        provider: Provider,
    ) -> Result<Option<Agent>, String> {
        Ok(self
            .agents(worktree)?
            .and_then(|all| pick_agent(&all, target, label, provider.as_str())))
    }
    /// The worker's last message.
    fn last_text(&self, worktree: &str, target: &str) -> Result<Option<String>, String>;
    /// Hand `prompt` to the agent; `false` when it cannot take it (the worktree is gone).
    fn send(&self, worktree: &str, target: &str, prompt: &str) -> Result<bool, String>;
    /// The projects and worktrees the app lists.
    fn inventory(&self, timeout: Duration) -> Result<Inventory, String>;
    /// A blank worktree `name` of `project` in `workspace`.
    fn create_worktree(
        &self,
        workspace: &str,
        project: &str,
        label: &str,
        name: &str,
    ) -> Result<Created, String>;
    /// Start the `provider` agent in an existing worktree, on `model` (`None`: the default).
    fn launch(
        &self,
        worktree: &str,
        provider: Provider,
        model: Option<&str>,
        label: &str,
        prompt: &str,
    ) -> Result<Created, String>;
    /// Register a closed worktree (files kept) again.
    fn worktree_open(&self, path: &str, label: Option<&str>) -> Result<(), String>;
    /// End the worktree's session, keep its files.
    fn worktree_close(&self, id: &str) -> Result<(), String>;
    /// Remove the worktree.
    fn worktree_delete(&self, id: &str) -> Result<(), String>;
    /// Remove the worktree even without an upstream: only once the work is on GitHub.
    fn worktree_delete_force(&self, id: &str) -> Result<(), String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(project: &str, name: &str, path: &str) -> NamedWorktree {
        NamedWorktree {
            project_id: project.into(),
            name: name.into(),
            path: path.into(),
            branch: Some(name.into()),
        }
    }

    #[test]
    fn find_worktree_matches_project_and_name() {
        let inv = Inventory {
            named: vec![named("p1", "a", "/wt/a"), named("p2", "b", "/wt/b")],
            ..Inventory::default()
        };
        let found = inv.find_worktree("p1", "a").unwrap();
        assert_eq!(found.path, "/wt/a");
        assert_eq!(found.branch.as_deref(), Some("a"));
        assert_eq!(inv.find_worktree("p2", "a"), None);
        assert_eq!(inv.find_worktree("p1", "b"), None);
    }

    #[test]
    fn primary_projects_key_on_the_real_path_and_the_last_entry_wins() {
        let inv = Inventory {
            primaries: vec![
                ("/r".into(), "p1".into()),
                ("/s".into(), "p2".into()),
                ("/r".into(), "p3".into()),
            ],
            ..Inventory::default()
        };
        let map = inv.primary_projects(|p| format!("real{p}"));
        assert_eq!(map.len(), 2);
        assert_eq!(map["real/r"], "p3");
        assert_eq!(map["real/s"], "p2");
    }
}
