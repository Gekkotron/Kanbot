//! Readers of the `se workspace list --json` answer that the two-step worker start needs
//! (docs/BEHAVIOR.md, A.1.8 and A.4): which workspace holds a project, whether
//! super.engineering can create worktrees there, and where a new worktree lives.
//!
//! The answer is walked, not decoded: the known shape is
//! `response.workspaces[].sections[].projects[].items[]`, and a flat list of items works too.

use std::collections::HashMap;

use serde_json::Value;

use super::launcher::{FoundWorktree, NamedWorktree, ProjectMeta};

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// `project_id` -> its workspace id and `blank_worktree_creation`. The first object that
/// names a project wins, so a project node is read before its items.
pub fn project_meta(data: &Value) -> HashMap<String, ProjectMeta> {
    fn walk(v: &Value, ws: Option<&str>, out: &mut HashMap<String, ProjectMeta>) {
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

/// Every item with a `project_id`, a `worktree` name and an absolute `path`, in the
/// answer's order.
pub fn named_worktrees(data: &Value) -> Vec<NamedWorktree> {
    fn walk(v: &Value, out: &mut Vec<NamedWorktree>) {
        match v {
            Value::Object(map) => {
                let path = text(v, "path").filter(|p| p.starts_with('/'));
                if let (Some(project_id), Some(name), Some(path)) =
                    (text(v, "project_id"), text(v, "worktree"), path)
                {
                    out.push(NamedWorktree {
                        project_id,
                        name,
                        path,
                        branch: text(v, "branch"),
                    });
                }
                map.values().for_each(|x| walk(x, out));
            }
            Value::Array(items) => items.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(data, &mut out);
    out
}

/// The item of project `project_id` whose `worktree` is `name`: its absolute `path` and its
/// `branch`.
pub fn find_worktree(data: &Value, project_id: &str, name: &str) -> Option<FoundWorktree> {
    named_worktrees(data)
        .into_iter()
        .find(|n| n.project_id == project_id && n.name == name)
        .map(|n| FoundWorktree {
            path: n.path,
            branch: n.branch,
        })
}

/// Every dict with `id`, `project_id` and `path` in a `se workspace list --json` answer.
pub fn workspace_items(data: &Value) -> Vec<Value> {
    fn walk(v: &Value, out: &mut Vec<Value>) {
        match v {
            Value::Object(map) => {
                let set = |k: &str| map.get(k).is_some_and(|x| !is_empty(x));
                if set("id") && set("project_id") && set("path") {
                    out.push(v.clone());
                }
                map.values().for_each(|x| walk(x, out));
            }
            Value::Array(items) => items.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(data, &mut out);
    out
}

fn is_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Bool(b) => !b,
        _ => false,
    }
}

/// Each primary checkout's path and its super.engineering project id, in the answer's order.
pub fn primary_pairs(data: &Value) -> Vec<(String, String)> {
    fn walk(v: &Value, out: &mut Vec<(String, String)>) {
        match v {
            Value::Object(map) => {
                let primary = map.get("is_primary").is_some_and(|p| !is_empty(p));
                let path = map
                    .get("path")
                    .and_then(Value::as_str)
                    .filter(|p| !p.is_empty());
                let project = map
                    .get("project_id")
                    .and_then(Value::as_str)
                    .filter(|p| !p.is_empty());
                if let (true, Some(path), Some(project)) = (primary, path, project) {
                    out.push((path.to_string(), project.to_string()));
                }
                map.values().for_each(|x| walk(x, out));
            }
            Value::Array(items) => items.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    walk(data, &mut found);
    found
}

/// realpath of each primary checkout -> its super.engineering project id.
pub fn primary_projects(data: &Value, real: impl Fn(&str) -> String) -> HashMap<String, String> {
    primary_pairs(data)
        .into_iter()
        .map(|(path, project)| (real(&path), project))
        .collect()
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
