//! `se`, the super.engineering command line: thin typed calls that build the exact command
//! lines of docs/BEHAVIOR.md, A.4 and parse the JSON answers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::Cmd;
use super::cmd::{CmdOutput, CmdSpec};

/// Timeout of the agent calls and of the preflight.
pub const AGENT_TIMEOUT: Duration = Duration::from_secs(20);
/// Timeout of the workspace list, delete and close calls (a delete removes a checkout).
pub const WORKTREE_TIMEOUT: Duration = Duration::from_secs(60);
/// Timeout of `worktree create`.
pub const CREATE_TIMEOUT: Duration = Duration::from_secs(120);

/// `PATH` for the tools the autopilot starts: the directory of `se`, then the usual ones.
pub fn tool_path(se_bin: &Path) -> String {
    let dir = se_bin.parent().map(|d| d.to_string_lossy().into_owned());
    format!(
        "{}:/opt/homebrew/bin:/usr/bin:/bin",
        dir.unwrap_or_default()
    )
}

/// One agent of `se agents list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeAgent {
    pub state: String,
    pub stable_target_id: Option<String>,
    pub provider_key: Option<String>,
}

/// The worker among a worktree's agents: the one whose id is `target`; with no target the
/// first `claude` agent. When `target` matches nothing (super.engineering ids expire when
/// the app restarts) the sole `claude` agent, never a guess among several.
pub fn pick_agent(agents: &[SeAgent], target: Option<&str>) -> Option<SeAgent> {
    let claude: Vec<&SeAgent> = agents
        .iter()
        .filter(|a| a.provider_key.as_deref() == Some("claude"))
        .collect();
    match target.filter(|t| !t.is_empty()) {
        None => claude.first().map(|a| (*a).clone()),
        Some(t) => agents
            .iter()
            .find(|a| a.stable_target_id.as_deref() == Some(t))
            .or_else(|| (claude.len() == 1).then(|| claude[0]))
            .cloned(),
    }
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

/// realpath of each primary checkout -> its super.engineering project id.
pub fn primary_projects(data: &Value, real: impl Fn(&str) -> String) -> HashMap<String, String> {
    let mut found = HashMap::new();
    fn walk(v: &Value, real: &dyn Fn(&str) -> String, out: &mut HashMap<String, String>) {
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
                    out.insert(real(path), project.to_string());
                }
                map.values().for_each(|x| walk(x, real, out));
            }
            Value::Array(items) => items.iter().for_each(|x| walk(x, real, out)),
            _ => {}
        }
    }
    walk(data, &real, &mut found);
    found
}

/// The worktree path and the agent target in the JSON answer of `se worktree create`.
///
/// The answer's exact shape is not documented, so it is searched: the path is the first
/// absolute string under `worktree_path`, `path` or `worktree`; the target is the first
/// string under `stable_target_id`.
pub fn parse_created(data: &Value) -> (Option<String>, Option<String>) {
    fn first_string(v: &Value, keys: &[&str], abs: bool) -> Option<String> {
        match v {
            Value::Object(map) => {
                for k in keys {
                    if let Some(s) = map.get(*k).and_then(Value::as_str)
                        && !s.is_empty()
                        && (!abs || s.starts_with('/'))
                    {
                        return Some(s.to_string());
                    }
                }
                map.values().find_map(|x| first_string(x, keys, abs))
            }
            Value::Array(items) => items.iter().find_map(|x| first_string(x, keys, abs)),
            _ => None,
        }
    }
    (
        first_string(data, &["worktree_path", "path", "worktree"], true),
        first_string(data, &["stable_target_id"], false),
    )
}

/// What `se` answered.
struct Reply {
    out: CmdOutput,
    json: Option<Value>,
}

/// The `se` binary, run through a [`Cmd`].
pub struct Se<'a> {
    cmd: &'a dyn Cmd,
    bin: PathBuf,
}

impl<'a> Se<'a> {
    pub fn new(cmd: &'a dyn Cmd, bin: &Path) -> Self {
        Se {
            cmd,
            bin: bin.to_path_buf(),
        }
    }

    fn exec(&self, args: &[&str], json_flag: &[&str], timeout: Duration) -> Result<Reply, String> {
        let spec = CmdSpec::new(self.bin.as_os_str())
            .args(args.iter().chain(json_flag))
            .env("PATH", tool_path(&self.bin))
            .timeout(timeout);
        let out = self
            .cmd
            .run(&spec)
            .map_err(|e| format!("se not runnable ({e})"))?;
        let json = serde_json::from_str(&out.stdout).ok();
        Ok(Reply { out, json })
    }

    /// A failed call's text: `se <a> <b> failed (<code>): <detail>`.
    fn failure(args: &[&str], reply: &Reply) -> String {
        let err = reply.json.as_ref().and_then(|j| j.get("error"));
        let field = |k: &str| {
            err.and_then(|e| e.get(k))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        };
        let raw = if reply.out.timed_out {
            "timed out".to_string()
        } else if let Some(d) = field("message").or_else(|| field("code")) {
            d.to_string()
        } else if !reply.out.stderr.is_empty() {
            reply.out.stderr.clone()
        } else {
            reply.out.stdout.clone()
        };
        let detail: String = raw.trim().chars().take(200).collect();
        let code = reply
            .out
            .code
            .map_or("signal".to_string(), |c| c.to_string());
        format!(
            "se {} failed ({code}): {detail}",
            args[..2.min(args.len())].join(" ")
        )
    }

    /// `--output json` call: `Ok(None)` when `se` says `not_found` (no such workspace).
    fn call(&self, args: &[&str]) -> Result<Option<Value>, String> {
        let reply = self.exec(args, &["--output", "json"], AGENT_TIMEOUT)?;
        if !reply.out.success() {
            let code = reply
                .json
                .as_ref()
                .and_then(|j| j.pointer("/error/code"))
                .and_then(Value::as_str);
            if code == Some("not_found") {
                return Ok(None);
            }
            return Err(Self::failure(args, &reply));
        }
        match reply.json {
            Some(j) if j.is_object() => Ok(Some(j)),
            _ => Err("se returned non-JSON output".into()),
        }
    }

    /// `--json` call: any failure is an error.
    fn call_json(&self, args: &[&str], timeout: Duration) -> Result<Value, String> {
        let reply = self.exec(args, &["--json"], timeout)?;
        match reply.json {
            Some(j) if reply.out.success() && j.is_object() => Ok(j),
            _ => Err(Self::failure(args, &reply)),
        }
    }

    /// `se agents list --worktree <root> --output json`: fails unless `se` runs and
    /// answers with a JSON object (any object, even an error, passes).
    pub fn probe(&self, root: &Path) -> Result<(), String> {
        let root = root.to_string_lossy();
        let reply = self.exec(
            &["agents", "list", "--worktree", &root],
            &["--output", "json"],
            AGENT_TIMEOUT,
        )?;
        match reply.json {
            Some(j) if j.is_object() => Ok(()),
            Some(_) => Err("se gave non-object JSON".into()),
            None => {
                let code = reply.out.code.map_or("signal".into(), |c| c.to_string());
                let err: String = reply.out.stderr.chars().take(200).collect();
                Err(format!("se gave no JSON (exit {code}): {err}"))
            }
        }
    }

    /// The worker in `worktree` (see [`pick_agent`]); `None` when there is no workspace.
    pub fn agent(&self, worktree: &str, target: Option<&str>) -> Result<Option<SeAgent>, String> {
        let Some(data) = self.call(&["agents", "list", "--worktree", worktree])? else {
            return Ok(None);
        };
        let agents: Vec<SeAgent> = data
            .pointer("/response/agents")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .map(|a| {
                        let text = |k: &str| a.get(k).and_then(Value::as_str).map(String::from);
                        SeAgent {
                            state: text("state").unwrap_or_default(),
                            stable_target_id: text("stable_target_id"),
                            provider_key: text("provider_key"),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(pick_agent(&agents, target))
    }

    /// The worker's last message: `se agent read ... --last 1`.
    pub fn last_text(&self, worktree: &str, target_id: &str) -> Result<Option<String>, String> {
        let to = format!("id:{target_id}");
        let Some(data) = self.call(&[
            "agent",
            "read",
            "--worktree",
            worktree,
            "--to",
            &to,
            "--last",
            "1",
        ])?
        else {
            return Ok(None);
        };
        Ok(data
            .pointer("/response/targets/0/messages")
            .and_then(Value::as_array)
            .and_then(|m| m.last())
            .and_then(|m| m.get("text"))
            .and_then(Value::as_str)
            .map(String::from))
    }

    /// `se agent send`; `false` when the workspace is gone.
    pub fn send(&self, worktree: &str, target_id: &str, prompt: &str) -> Result<bool, String> {
        let to = format!("id:{target_id}");
        Ok(self
            .call(&[
                "agent",
                "send",
                "--worktree",
                worktree,
                "--to",
                &to,
                "--prompt",
                prompt,
            ])?
            .is_some())
    }

    /// `se workspace list --json`.
    pub fn workspace_list(&self, timeout: Duration) -> Result<Value, String> {
        self.call_json(&["workspace", "list"], timeout)
    }

    /// `se worktree delete <id> --json` (never `--force`).
    pub fn worktree_delete(&self, id: &str) -> Result<(), String> {
        self.call_json(&["worktree", "delete", id], WORKTREE_TIMEOUT)
            .map(|_| ())
    }

    /// `se worktree close <id> --json`: ends the session, keeps the checkout.
    pub fn worktree_close(&self, id: &str) -> Result<(), String> {
        self.call_json(&["worktree", "close", id], WORKTREE_TIMEOUT)
            .map(|_| ())
    }

    /// Step one of a worker start: an exact blank worktree, which `se` allows from an
    /// external process: `se worktree create --workspace <ws> --project <p> --label <l>
    /// --worktree-name <name> --background --json`.
    pub fn worktree_create(
        &self,
        workspace: &str,
        project: &str,
        label: &str,
        name: &str,
    ) -> Result<Value, String> {
        self.call_json(
            &[
                "worktree",
                "create",
                "--workspace",
                workspace,
                "--project",
                project,
                "--label",
                label,
                "--worktree-name",
                name,
                "--background",
            ],
            CREATE_TIMEOUT,
        )
    }

    /// Step two: start the agent in an existing worktree: `se layout run tabs --worktree
    /// <path> --provider claude --label <l> --prompt <brief text> --output json`. Its
    /// `--from-file` takes a JSON-lines layout, not a prompt.
    pub fn layout_run_tabs(
        &self,
        worktree: &str,
        label: &str,
        prompt: &str,
    ) -> Result<Value, String> {
        let args = [
            "layout",
            "run",
            "tabs",
            "--worktree",
            worktree,
            "--provider",
            "claude",
            "--label",
            label,
            "--prompt",
            prompt,
        ];
        let reply = self.exec(&args, &["--output", "json"], WORKTREE_TIMEOUT)?;
        match reply.json {
            Some(j) if reply.out.success() && j.is_object() => Ok(j),
            _ => Err(Self::failure(&args, &reply)),
        }
    }
}

/// Whether a failed `se` call says that `se` itself refuses or is unavailable (text with
/// `forbidden`, `permission` or `unavailable`), as opposed to one card's start failing: no
/// card can start until that is fixed. Not the exit code: `se` exits 3 for a refusal and
/// for a conflict (a worktree name that already exists) alike.
pub fn is_refusal(error: &str) -> bool {
    let low = error.to_lowercase();
    ["forbidden", "permission", "unavailable"]
        .iter()
        .any(|w| low.contains(w))
}

#[cfg(test)]
#[path = "se_tests.rs"]
mod tests;
