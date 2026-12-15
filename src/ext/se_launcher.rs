//! super.engineering as a [`Launcher`]: the `se` calls of [`Se`] with their JSON answers
//! turned into the launcher types.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use super::launcher::{Agent, Created, Inventory, Launcher, WorktreeItem};
use super::se::{Se, parse_created, primary_pairs, workspace_items};
use super::se_workspace::{named_worktrees, project_meta};
use crate::domain::provider::Provider;

impl WorktreeItem {
    /// One item of `se workspace list --json`.
    pub fn from_se(item: &Value) -> Self {
        let text = |k: &str| {
            item.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let count = |k: &str| item.pointer(&format!("/local/{k}")).and_then(Value::as_i64);
        WorktreeItem {
            id: text("id"),
            project_id: text("project_id"),
            path: text("path"),
            worktree: text("worktree"),
            is_primary: item
                .get("is_primary")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            uncommitted: count("uncommitted"),
            unpushed: count("unpushed"),
            pr_state: item
                .pointer("/pr/state")
                .and_then(Value::as_str)
                .map(String::from),
        }
    }
}

/// The inventory in a `se workspace list --json` answer.
pub fn inventory_from(data: &Value) -> Inventory {
    Inventory {
        primaries: primary_pairs(data),
        meta: project_meta(data),
        items: workspace_items(data)
            .iter()
            .map(WorktreeItem::from_se)
            .collect(),
        named: named_worktrees(data),
    }
}

fn created(answer: &Value) -> Created {
    let (path, target) = parse_created(answer);
    Created { path, target }
}

impl Launcher for Se<'_> {
    fn name(&self) -> &'static str {
        "super.engineering"
    }

    fn probe(&self, root: &Path) -> Result<(), String> {
        Se::probe(self, root)
    }

    fn still_down(&self, root: &Path) -> bool {
        Se::still_down(self, root)
    }

    fn agents(&self, worktree: &str) -> Result<Option<Vec<Agent>>, String> {
        Se::agents(self, worktree)
    }

    fn last_text(&self, worktree: &str, target: &str) -> Result<Option<String>, String> {
        Se::last_text(self, worktree, target)
    }

    fn send(&self, worktree: &str, target: &str, prompt: &str) -> Result<bool, String> {
        Se::send(self, worktree, target, prompt)
    }

    fn inventory(&self, timeout: Duration) -> Result<Inventory, String> {
        self.workspace_list(timeout)
            .map(|data| inventory_from(&data))
    }

    fn create_worktree(
        &self,
        workspace: &str,
        project: &str,
        label: &str,
        name: &str,
    ) -> Result<Created, String> {
        self.worktree_create(workspace, project, label, name)
            .map(|a| created(&a))
    }

    fn launch(
        &self,
        worktree: &str,
        provider: Provider,
        model: Option<&str>,
        label: &str,
        prompt: &str,
    ) -> Result<Created, String> {
        self.layout_run_tabs(worktree, provider, model, label, prompt)
            .map(|a| created(&a))
    }

    fn worktree_open(&self, path: &str, label: Option<&str>) -> Result<(), String> {
        Se::worktree_open(self, path, label)
    }

    fn worktree_close(&self, id: &str) -> Result<(), String> {
        Se::worktree_close(self, id)
    }

    fn worktree_delete(&self, id: &str) -> Result<(), String> {
        Se::worktree_delete(self, id)
    }

    fn worktree_delete_force(&self, id: &str) -> Result<(), String> {
        Se::worktree_delete_force(self, id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::{CmdOutput, FakeCmd};
    use serde_json::json;

    fn real_shape() -> Value {
        json!({"response": {"workspaces": [
            {"id": "ws-1", "sections": [{"projects": [
                {"project_id": "p1", "blank_worktree_creation": "available", "items": [
                    {"id": "i1", "project_id": "p1", "path": "/srv/repo", "is_primary": true},
                    {"id": "i2", "project_id": "p1", "path": "/srv/wt/kb-t-1-x",
                     "worktree": "kb-t-1-x", "branch": "kb-t-1-x",
                     "local": {"uncommitted": 0, "unpushed": 2},
                     "pr": {"state": "MERGED"}}]}]}]}
        ]}})
    }

    #[test]
    fn an_se_item_becomes_a_worktree_item() {
        let item = WorktreeItem::from_se(
            &real_shape()["response"]["workspaces"][0]["sections"][0]["projects"][0]["items"][1],
        );
        assert_eq!(
            item,
            WorktreeItem {
                id: "i2".into(),
                project_id: "p1".into(),
                path: "/srv/wt/kb-t-1-x".into(),
                worktree: "kb-t-1-x".into(),
                is_primary: false,
                uncommitted: Some(0),
                unpushed: Some(2),
                pr_state: Some("MERGED".into()),
            }
        );
        let bare = WorktreeItem::from_se(&json!({"id": "x", "is_primary": "yes"}));
        assert!(!bare.is_primary);
        assert_eq!((bare.uncommitted, bare.pr_state), (None, None));
    }

    #[test]
    fn the_workspace_list_gives_the_whole_inventory() {
        let inv = inventory_from(&real_shape());
        assert_eq!(inv.primaries, vec![("/srv/repo".into(), "p1".into())]);
        assert_eq!(inv.meta["p1"].workspace_id.as_deref(), Some("ws-1"));
        assert_eq!(inv.items.len(), 2);
        assert!(inv.items[0].is_primary);
        let found = inv.find_worktree("p1", "kb-t-1-x").unwrap();
        assert_eq!(found.path, "/srv/wt/kb-t-1-x");
        assert_eq!(found.branch.as_deref(), Some("kb-t-1-x"));
    }

    #[test]
    fn create_and_launch_answers_give_the_path_and_the_target() {
        let fake = FakeCmd::new();
        fake.on(
            "/bin/se worktree create",
            CmdOutput::ok(r#"{"response":{"worktree":{"path":"/wt/a"}}}"#),
        );
        fake.on(
            "/bin/se layout run tabs",
            CmdOutput::ok(r#"{"response":{"stable_target_id":"t:9"}}"#),
        );
        let se = Se::new(&fake, Path::new("/bin/se"));
        let launcher: &dyn Launcher = &se;
        let made = launcher.create_worktree("ws", "p1", "T-1 x", "kb-t-1-x");
        assert_eq!(
            made,
            Ok(Created {
                path: Some("/wt/a".into()),
                target: None
            })
        );
        let run = launcher
            .launch("/wt/a", Provider::Claude, None, "T-1 x", "go")
            .unwrap();
        assert_eq!(run.target.as_deref(), Some("t:9"));
        assert_eq!(launcher.name(), "super.engineering");
    }
}
