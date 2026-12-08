//! Readers of the `se workspace list --json` answer that the two-step worker start needs
//! (docs/BEHAVIOR.md, A.1.8 and A.4): which workspace holds a project, whether
//! super.engineering can create worktrees there, and where a new worktree lives.
//!
//! The answer is walked, not decoded: the known shape is
//! `response.workspaces[].sections[].projects[].items[]`, and a flat list of items works too.

use std::collections::HashMap;

use serde_json::Value;

/// What the workspace list says about one super.engineering project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeProjectMeta {
    /// The `id` (or `workspace_id`) of the workspace entry that holds the project.
    pub workspace_id: Option<String>,
    /// `blank_worktree_creation`, when the project says anything about it.
    pub blank_worktree_creation: Option<String>,
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// `project_id` -> its workspace id and `blank_worktree_creation`. The first object that
/// names a project wins, so a project node is read before its items.
pub fn project_meta(data: &Value) -> HashMap<String, SeProjectMeta> {
    fn walk(v: &Value, ws: Option<&str>, out: &mut HashMap<String, SeProjectMeta>) {
        match v {
            Value::Object(map) => {
                if let Some(project) = text(v, "project_id") {
                    let blank = map
                        .get("blank_worktree_creation")
                        .filter(|b| !b.is_null())
                        .map(|b| b.as_str().map_or_else(|| b.to_string(), String::from));
                    let entry = out.entry(project).or_default();
                    if entry.workspace_id.is_none() {
                        entry.workspace_id = ws.map(String::from);
                    }
                    if entry.blank_worktree_creation.is_none() {
                        entry.blank_worktree_creation = blank;
                    }
                }
                for (key, child) in map {
                    match (key.as_str(), child) {
                        ("workspaces", Value::Array(list)) => {
                            for el in list {
                                let id = text(el, "workspace_id").or_else(|| text(el, "id"));
                                walk(el, id.as_deref().or(ws), out);
                            }
                        }
                        _ => walk(child, ws, out),
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|x| walk(x, ws, out)),
            _ => {}
        }
    }
    let mut out = HashMap::new();
    walk(data, None, &mut out);
    out
}

/// A worktree found in the workspace list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundWorktree {
    pub path: String,
    pub branch: Option<String>,
}

/// The item of project `project_id` whose `worktree` is `name`: its absolute `path` and its
/// `branch`.
pub fn find_worktree(data: &Value, project_id: &str, name: &str) -> Option<FoundWorktree> {
    match data {
        Value::Object(map) => {
            let mine = text(data, "project_id").as_deref() == Some(project_id)
                && text(data, "worktree").as_deref() == Some(name);
            if mine && let Some(path) = text(data, "path").filter(|p| p.starts_with('/')) {
                return Some(FoundWorktree {
                    path,
                    branch: text(data, "branch"),
                });
            }
            map.values()
                .find_map(|x| find_worktree(x, project_id, name))
        }
        Value::Array(items) => items
            .iter()
            .find_map(|x| find_worktree(x, project_id, name)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn real_shape() -> Value {
        json!({"response": {"workspaces": [
            {"id": "ws-1", "sections": [{"projects": [
                {"project_id": "p1", "blank_worktree_creation": "available", "items": [
                    {"id": "i1", "project_id": "p1", "path": "/srv/repo", "is_primary": true},
                    {"id": "i2", "project_id": "p1", "path": "/srv/wt/kb-t-1-x",
                     "worktree": "kb-t-1-x", "branch": "kb-t-1-x"}]}]}]},
            {"id": "ws-2", "sections": [{"projects": [
                {"project_id": "p2", "blank_worktree_creation": "needs_setup", "items": [
                    {"id": "i3", "project_id": "p2", "path": "/srv/other", "is_primary": true}]}]}]}
        ]}})
    }

    #[test]
    fn meta_gives_the_workspace_and_the_blank_state_of_each_project() {
        let meta = project_meta(&real_shape());
        assert_eq!(meta["p1"].workspace_id.as_deref(), Some("ws-1"));
        assert_eq!(
            meta["p1"].blank_worktree_creation.as_deref(),
            Some("available")
        );
        assert_eq!(meta["p2"].workspace_id.as_deref(), Some("ws-2"));
        assert_eq!(
            meta["p2"].blank_worktree_creation.as_deref(),
            Some("needs_setup")
        );
    }

    #[test]
    fn a_flat_item_list_names_its_own_workspace_and_a_missing_field_is_none() {
        let flat = json!({"workspaces": [{"id": "w-p1", "project_id": "p1", "path": "/r"}]});
        let meta = project_meta(&flat);
        assert_eq!(meta["p1"].workspace_id.as_deref(), Some("w-p1"));
        assert_eq!(meta["p1"].blank_worktree_creation, None);
    }

    #[test]
    fn a_worktree_is_found_by_project_and_name() {
        let found = find_worktree(&real_shape(), "p1", "kb-t-1-x").unwrap();
        assert_eq!(found.path, "/srv/wt/kb-t-1-x");
        assert_eq!(found.branch.as_deref(), Some("kb-t-1-x"));
        assert_eq!(find_worktree(&real_shape(), "p2", "kb-t-1-x"), None);
        assert_eq!(find_worktree(&real_shape(), "p1", "other"), None);
    }
}
