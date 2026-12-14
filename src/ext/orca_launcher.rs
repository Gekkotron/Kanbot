//! Orca as a [`Launcher`] (docs/superpowers/specs/2026-12-11-orca-launcher-design.md): the
//! calls of [`Orca`] with their answers turned into the launcher types.
//!
//! - A repo is a project; its id stands for the workspace too.
//! - Worktrees and agents are named by path (`--worktree path:<p>`), and items by Orca's
//!   worktree id (`id:<repo-id>::<path>`).
//! - Orca sends messages only to chat agents. A terminal agent answers `false` to
//!   [`Launcher::send`], so a comment wake launches a new session in the same worktree;
//!   [`Launcher::launch`] first closes the terminal of each terminal Claude agent listed
//!   there, so two workers never share it. Only those panes: a person's shells, dev servers
//!   and other agents in the worktree keep running. The relay, which also gets `false`, kills
//!   nothing and tries again on a later pass.

use std::path::Path;
use std::time::Duration;

use super::launcher::{Agent, Created, Inventory, Launcher};
use super::orca::Orca;
use super::orca_errors::{is_unreachable, not_launched};
use super::orca_parse::inventory;

impl Launcher for Orca<'_> {
    fn name(&self) -> &'static str {
        "Orca"
    }

    fn probe(&self, _root: &Path) -> Result<(), String> {
        self.status()
    }

    fn still_down(&self, _root: &Path) -> bool {
        match self.status() {
            Ok(()) => false,
            Err(e) => is_unreachable(&e),
        }
    }

    fn agents(&self, worktree: &str) -> Result<Option<Vec<Agent>>, String> {
        Ok(self
            .agent_list(worktree)?
            .map(|all| all.into_iter().map(|a| a.agent).collect()))
    }

    fn last_text(&self, _worktree: &str, target: &str) -> Result<Option<String>, String> {
        self.agent_read(target)
    }

    fn send(&self, _worktree: &str, target: &str, prompt: &str) -> Result<bool, String> {
        self.agent_send(target, prompt)
    }

    fn inventory(&self, timeout: Duration) -> Result<Inventory, String> {
        let (repos, worktrees) = self.lists(timeout)?;
        Ok(inventory(&repos, &worktrees))
    }

    fn create_worktree(
        &self,
        _workspace: &str,
        project: &str,
        label: &str,
        name: &str,
    ) -> Result<Created, String> {
        self.worktree_create(project, label, name)
    }

    fn launch(
        &self,
        worktree: &str,
        model: Option<&str>,
        label: &str,
        prompt: &str,
    ) -> Result<Created, String> {
        // Only a timeout of `agent launch` itself may have launched an agent.
        let listed = self
            .agent_list(worktree)
            .map_err(not_launched)?
            .unwrap_or_default();
        // The panes of the old terminal Claude agents, matched to their terminals by leaf.
        let leaves: Vec<&str> = listed
            .iter()
            .filter(|a| a.terminal && a.agent.provider_key.as_deref() == Some("claude"))
            .filter_map(|a| a.leaf.as_deref())
            .collect();
        if !leaves.is_empty() {
            let handles = self.terminals_at(worktree, &leaves).map_err(not_launched)?;
            for handle in handles {
                self.terminal_close(&handle).map_err(not_launched)?;
            }
        }
        self.agent_launch(worktree, model, label, prompt)
    }

    /// Nothing to do: Orca keeps a worktree registered until it is removed.
    fn worktree_open(&self, _path: &str, _label: Option<&str>) -> Result<(), String> {
        Ok(())
    }

    fn worktree_close(&self, id: &str) -> Result<(), String> {
        self.terminals_close(&format!("id:{id}"))
    }

    fn worktree_delete(&self, id: &str) -> Result<(), String> {
        self.worktree_rm(id, false)
    }

    fn worktree_delete_force(&self, id: &str) -> Result<(), String> {
        self.worktree_rm(id, true)
    }
}

#[cfg(test)]
#[path = "orca_launcher_tests.rs"]
mod tests;
