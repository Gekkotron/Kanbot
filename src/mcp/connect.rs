//! `kanbot connect`: point a project directory's `.mcp.json` and CLAUDE.md at this board
//! (docs/BEHAVIOR.md, B.3.5). The REST route `POST /api/projects/{id}/connect` calls
//! [`connect`] too.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::DEFAULT_URL;
use super::claude_md::{self, BlockInfo};
use crate::config::expand_home;
use crate::store::{OpenMode, Store, projects, sources};

pub const DEFAULT_ALIAS: &str = "agent-kanban";

/// What a connect run needs from its surroundings; injectable for tests.
#[derive(Debug, Clone)]
pub struct ConnectEnv {
    /// The `command` of the entry written: the absolute path of the kanbot binary.
    pub command: String,
    /// The board's base URL for the CLAUDE.md block (`KANBAN_URL`).
    pub board_url: String,
    /// The home directory, for `~` in paths.
    pub home: Option<PathBuf>,
}

impl ConnectEnv {
    /// The running binary, the environment and the user's home.
    pub fn from_process() -> Self {
        ConnectEnv {
            command: std::env::current_exe()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| "kanbot".into()),
            board_url: crate::config::env_var("KANBAN_URL").unwrap_or_else(|| DEFAULT_URL.into()),
            home: directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()),
        }
    }
}

/// Why a connect failed; the texts are the contract.
#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    /// The project does not exist (REST 404).
    #[error("{0}")]
    UnknownProject(String),
    /// Anything else wrong with the input: a bad path, a bad file (REST 400).
    #[error("{0}")]
    Invalid(String),
}

fn invalid(e: impl std::fmt::Display) -> ConnectError {
    ConnectError::Invalid(e.to_string())
}

/// One connect request.
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub dir: PathBuf,
    pub project_id: String,
    pub db: PathBuf,
    pub alias: Option<String>,
    pub actor: Option<String>,
    /// Leave CLAUDE.md alone.
    pub no_claude_md: bool,
    pub dry_run: bool,
}

/// The result JSON of B.3.5: `{mcp_json, alias, db, project_id, dry_run, claude_md}`
/// (`claude_md` is left out with `no_claude_md`).
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub json: Value,
    /// Whether `.mcp.json` differs from what was there.
    pub changed: bool,
}

/// Connect a project directory. Nothing is written when `req.dry_run`.
pub fn connect(req: &Request, env: &ConnectEnv) -> Result<Outcome, ConnectError> {
    let dir = absolute(&req.dir, env);
    if !dir.is_dir() {
        return Err(invalid(format!("not a directory: {}", dir.display())));
    }
    let db = absolute(&req.db, env);
    let store = Store::open(&db, OpenMode::Existing).map_err(invalid)?;
    let (project, plan_files) = store
        .read(|c| {
            let project = projects::get(c, &req.project_id)?;
            let plan = if project.is_some() {
                sources::plan_files(c, &req.project_id)?
            } else {
                Vec::new()
            };
            Ok((project, plan))
        })
        .map_err(invalid)?;
    let Some(project) = project else {
        let known = store
            .read(|c| projects::list(c, true))
            .map_err(invalid)?
            .into_iter()
            .map(|p| p.id)
            .collect::<Vec<_>>()
            .join(", ");
        return Err(ConnectError::UnknownProject(format!(
            "unknown project: {} (known: {known})",
            req.project_id
        )));
    };
    let mcp_file = dir.join(".mcp.json");
    let existing = read_object(&mcp_file)?;
    let (data, alias) = merge(existing, req, &db, env)
        .map_err(|e| invalid(format!("{}: {e}", mcp_file.display())))?;
    let text = to_text(&data);
    let changed = std::fs::read_to_string(&mcp_file).ok().as_deref() != Some(text.as_str());
    if !req.dry_run {
        std::fs::write(&mcp_file, text).map_err(invalid)?;
    }
    let mut out = Map::new();
    out.insert("mcp_json".into(), json!(mcp_file.to_string_lossy()));
    out.insert("alias".into(), json!(alias));
    out.insert("db".into(), json!(db.to_string_lossy()));
    out.insert("project_id".into(), json!(req.project_id));
    out.insert("dry_run".into(), json!(req.dry_run));
    if !req.no_claude_md {
        let claude = dir.join("CLAUDE.md");
        let files = if req.dry_run {
            vec![claude]
        } else {
            let info = BlockInfo {
                project_id: &req.project_id,
                project_name: &project.name,
                alias: &alias,
                board_url: &env.board_url,
                plan_files: &plan_files,
            };
            claude_md::update(&claude, &info).map_err(invalid)?
        };
        let names: Vec<_> = files.iter().map(|p| p.to_string_lossy()).collect();
        out.insert("claude_md".into(), json!(names));
    }
    Ok(Outcome {
        json: Value::Object(out),
        changed,
    })
}

/// `~` expanded, then made absolute and, when it exists, resolved.
pub fn absolute(path: &Path, env: &ConnectEnv) -> PathBuf {
    let expanded = expand_home(&path.to_string_lossy(), env.home.as_deref());
    let abs = if expanded.is_absolute() {
        expanded
    } else {
        std::env::current_dir().unwrap_or_default().join(expanded)
    };
    abs.canonicalize().unwrap_or(abs)
}

/// The JSON object in `path`, empty when the file is missing.
pub fn read_object(path: &Path) -> Result<Map<String, Value>, ConnectError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(invalid(format!("{}: {e}", path.display()))),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(invalid(format!(
            "{}: top level must be an object",
            path.display()
        ))),
        Err(e) => Err(invalid(format!("{}: {e}", path.display()))),
    }
}

/// Indent 2, non-ASCII kept as is, one trailing newline.
pub fn to_text(data: &Map<String, Value>) -> String {
    let mut text = serde_json::to_string_pretty(data).unwrap_or_default();
    text.push('\n');
    text
}

/// Whether a server entry starts a kanban MCP server: an agent-kanban one (its args mention
/// `kanban_mcp`) or a kanbot one (its command is the kanbot binary).
pub fn is_kanban_entry(cfg: &Value) -> bool {
    mentions_kanban_mcp(cfg) || runs_kanbot(cfg)
}

/// An entry written by agent-kanban: `python -m kanban_mcp`.
pub fn mentions_kanban_mcp(cfg: &Value) -> bool {
    cfg["args"].as_array().is_some_and(|args| {
        args.iter()
            .map(|a| {
                a.as_str()
                    .map(String::from)
                    .unwrap_or_else(|| a.to_string())
            })
            .collect::<Vec<_>>()
            .join(" ")
            .contains("kanban_mcp")
    })
}

fn runs_kanbot(cfg: &Value) -> bool {
    cfg["command"]
        .as_str()
        .and_then(|c| Path::new(c).file_stem())
        .is_some_and(|stem| stem == "kanbot")
}

/// The name of the existing entry that runs a kanban server, if any.
pub fn detect_alias(servers: &Map<String, Value>) -> Option<String> {
    servers
        .iter()
        .find(|(_, cfg)| cfg.is_object() && is_kanban_entry(cfg))
        .map(|(name, _)| name.clone())
}

fn fresh_entry(req: &Request, db: &Path, env: &ConnectEnv) -> Map<String, Value> {
    let entry = json!({
        "type": "stdio",
        "command": env.command,
        "args": ["mcp"],
        "env": {
            "KANBAN_DB": db.to_string_lossy(),
            "KANBAN_PROJECT_ID": req.project_id,
            "KANBAN_ACTOR": req.actor.as_deref().unwrap_or("claude"),
        },
    });
    entry.as_object().cloned().unwrap_or_default()
}

/// Merge the kanban server into the file's data. An existing entry is rewritten in place:
/// only what says which kanban (`command`, `args`, `type` if missing, `KANBAN_DB`,
/// `KANBAN_PROJECT_ID`) changes; every other key survives, so running connect again never
/// loosens a setting someone made. Entries from agent-kanban also lose `cwd` and
/// `env.PYTHONPATH`. Returns the data and the alias used.
fn merge(
    mut data: Map<String, Value>,
    req: &Request,
    db: &Path,
    env: &ConnectEnv,
) -> Result<(Map<String, Value>, String), &'static str> {
    let servers = data
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or("\"mcpServers\" must be an object")?;
    let alias = req
        .alias
        .clone()
        .or_else(|| detect_alias(servers))
        .unwrap_or_else(|| DEFAULT_ALIAS.into());
    let fresh = fresh_entry(req, db, env);
    let merged = match servers.get(&alias) {
        Some(Value::Object(current)) => rewrite(current, &fresh, req),
        _ => fresh,
    };
    servers.insert(alias.clone(), Value::Object(merged));
    Ok((data, alias))
}

fn rewrite(
    current: &Map<String, Value>,
    fresh: &Map<String, Value>,
    req: &Request,
) -> Map<String, Value> {
    let from_python = mentions_kanban_mcp(&Value::Object(current.clone()));
    let mut merged = current.clone();
    for key in ["command", "args"] {
        merged.insert(key.into(), fresh[key].clone());
    }
    if from_python {
        merged.shift_remove("cwd");
    }
    merged
        .entry("type")
        .or_insert_with(|| fresh["type"].clone());
    let mut env = current
        .get("env")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if from_python {
        env.shift_remove("PYTHONPATH");
    }
    for key in ["KANBAN_DB", "KANBAN_PROJECT_ID"] {
        env.insert(key.into(), fresh["env"][key].clone());
    }
    if req.actor.is_some() || !env.contains_key("KANBAN_ACTOR") {
        env.insert("KANBAN_ACTOR".into(), fresh["env"]["KANBAN_ACTOR"].clone());
    }
    merged.insert("env".into(), Value::Object(env));
    merged
}

/// Rewrite an existing entry to run kanbot, keeping its env and other keys: the
/// `~/.claude.json` flavour of [`rewrite`], which has no project of its own to name.
pub fn retarget_entry(current: &Map<String, Value>, env: &ConnectEnv) -> Map<String, Value> {
    let from_python = mentions_kanban_mcp(&Value::Object(current.clone()));
    let mut merged = current.clone();
    merged.insert("command".into(), json!(env.command));
    merged.insert("args".into(), json!(["mcp"]));
    merged.entry("type").or_insert_with(|| json!("stdio"));
    if from_python {
        merged.shift_remove("cwd");
        if let Some(Value::Object(vars)) = merged.get_mut("env") {
            vars.shift_remove("PYTHONPATH");
        }
    }
    merged
}

#[cfg(test)]
#[path = "connect_tests.rs"]
mod tests;
