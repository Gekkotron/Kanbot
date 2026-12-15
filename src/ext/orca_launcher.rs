//! Orca as a [`Launcher`] (docs/superpowers/specs/2026-12-11-orca-launcher-design.md): the
//! calls of [`Orca`] with their answers turned into the launcher types.
//!
//! - A repo is a project; its id stands for the workspace too.
//! - Worktrees and agents are named by path (`--worktree path:<p>`), and items by Orca's
//!   worktree id (`id:<repo-id>::<path>`).
//! - Orca sends messages only to chat agents. A terminal agent answers `false` to
//!   [`Launcher::send`], so a comment wake launches a new session in the same worktree;
//!   [`Launcher::launch`] first closes the terminal of each terminal agent of the worker's
//!   CLI listed there, so two workers never share it. Only those panes: a person's shells,
//!   dev servers and other agents in the worktree keep running, unless an old agent's pane
//!   matches no listed terminal while others run, Orca cut the terminal list short, or its
//!   tab is pinned; then every terminal of the worktree is closed. The relay, which also gets `false`, kills nothing and tries again on
//!   a later pass.

use std::path::Path;
use std::time::Duration;

use super::launcher::{Agent, Created, Inventory, Launcher};
use super::orca::Orca;
use super::orca_errors::{code, is_timeout, is_unreachable, not_launched, operation_id};
use super::orca_parse::{OrcaAgent, inventory};
use super::se_agent::is_live;
use crate::domain::provider::Provider;

impl Orca<'_> {
    /// The one live `provider` agent of `worktree` that was not there before the launch (`known`
    /// holds the ids then listed; Orca has no tab label to find it by, and a terminal agent
    /// has no id until it reports). `None` when there is none, several, or the list fails.
    fn started_since(
        &self,
        worktree: &str,
        provider: Provider,
        known: &[String],
    ) -> Option<Created> {
        let now = self.agent_list(worktree).ok()??;
        let mut new = now.iter().filter(|a| {
            a.agent.provider_key.as_deref() == Some(provider.as_str())
                && is_live(&a.agent)
                && a.agent
                    .stable_target_id
                    .as_ref()
                    .is_none_or(|id| !known.contains(id))
        });
        match (new.next(), new.next()) {
            (Some(one), None) => Some(Created {
                path: None,
                target: one.agent.stable_target_id.clone(),
            }),
            _ => None,
        }
    }

    /// Closes the terminal of each terminal `provider` agent of `listed`, matched to its
    /// terminal by pane leaf. Fails safe to the whole worktree (`--all`) when an agent's pane
    /// cannot be told apart from the other terminals still listed, when Orca cut the terminal
    /// list short, or when its tab is pinned (Orca closes a pinned tab only with `--all`).
    fn close_old_agents(
        &self,
        worktree: &str,
        provider: Provider,
        listed: &[OrcaAgent],
        label: &str,
    ) -> Result<(), String> {
        let old: Vec<Option<&str>> = listed
            .iter()
            .filter(|a| a.terminal && a.agent.provider_key.as_deref() == Some(provider.as_str()))
            .map(|a| a.leaf.as_deref())
            .collect();
        if old.is_empty() {
            return Ok(());
        }
        let all = || {
            tracing::warn!("dispatch: {label}: closing every terminal of {worktree}");
            self.terminals_close(&format!("path:{worktree}"))
        };
        // A list Orca cut short may hide an old agent's pane past its last row.
        let rows = match self.terminal_list(worktree) {
            Ok(rows) => rows,
            Err(e) if code(&e) == Some("list_truncated") => return all(),
            Err(e) => return Err(e),
        };
        let (theirs, others): (Vec<_>, Vec<_>) = rows
            .iter()
            .partition(|t| old.iter().flatten().any(|l| t.at(l)));
        let unmatched = old
            .iter()
            .any(|l| l.is_none_or(|l| !theirs.iter().any(|t| t.at(l))));
        // An agent with no row left among no other terminals has already ended.
        if unmatched && !others.is_empty() {
            return all();
        }
        for t in theirs {
            match self.terminal_close(&t.handle) {
                Ok(()) => {}
                Err(e) if code(&e) == Some("terminal_tab_pinned") => return all(),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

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
        provider: Provider,
        model: Option<&str>,
        label: &str,
        prompt: &str,
    ) -> Result<Created, String> {
        // Only a timeout of `agent launch` itself may have launched an agent.
        let listed = self
            .agent_list(worktree)
            .map_err(not_launched)?
            .unwrap_or_default();
        self.close_old_agents(worktree, provider, &listed, label)
            .map_err(not_launched)?;
        let known: Vec<_> = listed
            .iter()
            .filter_map(|a| a.agent.stable_target_id.clone())
            .collect();
        let error = match self.agent_launch(worktree, provider, model, label, prompt, None) {
            Ok(made) => return Ok(made),
            Err(e) if is_timeout(&e) => e,
            Err(e) => return Err(e),
        };
        // The reply was lost: the agent may run. Orca names a launch in its error, and
        // `--retry-launch` replays it without starting another.
        if let Some(op) = operation_id(&error) {
            match self.agent_launch(worktree, provider, model, label, prompt, Some(op)) {
                Ok(made) => return Ok(made),
                Err(e) => tracing::warn!("dispatch: {label}: launch replay failed: {e}"),
            }
        } else if let Some(made) = self.started_since(worktree, provider, &known) {
            // Kanbot killed the call, so Orca's error names nothing to replay.
            tracing::warn!("dispatch: {label}: launch reply lost but a new agent runs; using it");
            return Ok(made);
        }
        Err(error)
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
