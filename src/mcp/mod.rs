//! The MCP server (docs/BEHAVIOR.md, B.3): the 16 `kanban_*` tools over stdio
//! (`kanbot mcp`) and streamable HTTP (`/mcp`), plus `kanbot connect`.
//!
//! - [`args`]: tool definitions carried over verbatim, strict argument checks.
//! - [`Core`]: the shared state and [`Core::call`], which runs one tool and returns the
//!   `{"ok":true,"data":...}` / `{"ok":false,"error":...}` envelope. Tools never raise.
//! - [`handler`]: the rmcp `ServerHandler` that exposes [`Core`].
//! - [`stdio`], [`http`]: the two transports. [`kick`]: the best-effort nudge to the board.
//! - [`connect`], [`claude_md`], [`connect_all`]: writing `.mcp.json` and the CLAUDE.md block.

pub mod args;
pub mod claude_md;
pub mod connect;
pub mod connect_all;
pub mod handler;
pub mod http;
pub mod kick;
pub mod stdio;
mod tools;
mod tools_write;
pub mod trim;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

use crate::config::env_var;
use crate::store::{DefaultProject, OpenMode, Store};

/// The environment a tool call runs in (docs/BEHAVIOR.md, B.3.1).
#[derive(Debug, Clone)]
pub struct Settings {
    /// Who a change is recorded as when a tool gets no `actor`: `KANBAN_ACTOR`, else `claude`.
    pub actor: String,
    /// `KANBAN_PROJECT_ID`: the scope of read tools and the project of new cards.
    pub project_id: Option<String>,
    /// Raw `KANBAN_MCP_HUMAN_ONLY` (statuses agents may not use); unset means `done`.
    pub human_only: Option<String>,
    /// `KANBAN_URL` without a trailing slash: card links and the kick target.
    pub base_url: String,
    /// The default project, used by `kanban_create` when nothing else names one.
    pub default_project_id: String,
}

pub const DEFAULT_URL: &str = "http://localhost:7777";

impl Settings {
    pub fn from_env() -> Self {
        Settings {
            actor: env_var("KANBAN_ACTOR").unwrap_or_else(|| "claude".into()),
            project_id: env_var("KANBAN_PROJECT_ID"),
            human_only: std::env::var("KANBAN_MCP_HUMAN_ONLY").ok(),
            base_url: base_url(env_var("KANBAN_URL").as_deref()),
            default_project_id: DefaultProject::from_env().id,
        }
    }
}

/// `KANBAN_URL` (or the default) without a trailing slash.
pub fn base_url(raw: Option<&str>) -> String {
    raw.unwrap_or(DEFAULT_URL).trim_end_matches('/').to_string()
}

/// Called after every successful write, to tell the board something changed.
pub type Kick = Arc<dyn Fn() + Send + Sync>;

enum Source {
    Ready(Store),
    /// Opened on first use and never created: a wrong `KANBAN_DB` is an error the agent
    /// reports, not a private empty board.
    Lazy {
        path: PathBuf,
        open: Mutex<Option<Store>>,
    },
}

/// Everything a tool call needs.
pub struct Core {
    source: Source,
    pub att_dir: PathBuf,
    pub settings: Settings,
    kick: Kick,
}

impl Core {
    /// A server on an already open store (`/mcp`, tests).
    pub fn new(store: Store, att_dir: &Path, settings: Settings, kick: Kick) -> Self {
        Core {
            source: Source::Ready(store),
            att_dir: att_dir.to_path_buf(),
            settings,
            kick,
        }
    }

    /// A server that opens the database at `path` on first use (`kanbot mcp`).
    pub fn lazy(path: &Path, att_dir: &Path, settings: Settings, kick: Kick) -> Self {
        Core {
            source: Source::Lazy {
                path: path.to_path_buf(),
                open: Mutex::new(None),
            },
            att_dir: att_dir.to_path_buf(),
            settings,
            kick,
        }
    }

    fn store(&self) -> Result<Store, String> {
        match &self.source {
            Source::Ready(s) => Ok(s.clone()),
            Source::Lazy { path, open } => {
                let mut slot = open.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(s) = slot.as_ref() {
                    return Ok(s.clone());
                }
                let store = Store::open(path, OpenMode::Existing).map_err(|e| e.to_string())?;
                *slot = Some(store.clone());
                Ok(store)
            }
        }
    }

    /// Run the tool `name` and return its envelope. Blocks on the database. `actor` is who
    /// the change is recorded as unless the call names one.
    pub fn call(&self, actor: &str, name: &str, args: Option<Map<String, Value>>) -> Value {
        let Some(def) = args::find(name) else {
            return err(format!("unknown tool: {name}"));
        };
        let args = match args::validate(def, args) {
            Ok(a) => a,
            Err(msg) => return err(msg),
        };
        let store = match self.store() {
            Ok(s) => s,
            Err(msg) => return err(msg),
        };
        let ctx = tools::Ctx {
            core: self,
            store,
            actor,
        };
        match tools::run(&ctx, name, &args) {
            Ok(data) => {
                if tools::is_write(name) {
                    (self.kick)();
                }
                json!({"ok": true, "data": data})
            }
            Err(msg) => err(msg),
        }
    }
}

fn err(msg: String) -> Value {
    json!({"ok": false, "error": msg})
}

#[cfg(test)]
mod tests_core;
#[cfg(test)]
mod tests_http;
#[cfg(test)]
mod tests_tools;
#[cfg(test)]
mod tests_tools_write;
#[cfg(test)]
pub(crate) mod testutil;
