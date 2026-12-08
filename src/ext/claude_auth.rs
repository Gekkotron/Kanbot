//! The `claude` commands behind the settings UI (docs/BEHAVIOR.md, B.2.3): finding the
//! binary the way the board always has, `auth status` and `auth login`.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::claude::resolve_bin;
use super::cmd::{Cmd, CmdSpec};

/// `claude auth status` gets this long.
pub const STATUS_TIMEOUT: Duration = Duration::from_secs(10);
/// Most characters of unparseable output echoed back.
const RAW_MAX: usize = 200;

/// Where the board looks for `claude`: the environment's `CLAUDE_BIN`, the home directory
/// and the `PATH`.
#[derive(Debug, Clone, Default)]
pub struct Lookup {
    pub claude_bin: Option<String>,
    pub home: Option<PathBuf>,
    pub path: String,
}

impl Lookup {
    /// `CLAUDE_BIN`, the user's home and `PATH` of this process.
    pub fn from_process() -> Self {
        Lookup {
            claude_bin: crate::config::env_var("CLAUDE_BIN"),
            home: directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()),
            path: std::env::var("PATH").unwrap_or_default(),
        }
    }
}

fn executable(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// `CLAUDE_BIN` when it is an executable file; else the review runner's search
/// ([`resolve_bin`]) over a `PATH` widened with `~/.local/bin`, `~/.npm-global/bin` and
/// `/opt/homebrew/bin`, since a service may start with a narrow one.
pub fn find_bin(cmd: &dyn Cmd, lookup: &Lookup) -> Option<PathBuf> {
    if let Some(bin) = lookup.claude_bin.as_deref().map(Path::new)
        && executable(bin)
    {
        return Some(bin.to_path_buf());
    }
    let mut dirs: Vec<String> = Vec::new();
    if let Some(home) = &lookup.home {
        dirs.push(home.join(".local/bin").to_string_lossy().into_owned());
        dirs.push(home.join(".npm-global/bin").to_string_lossy().into_owned());
    }
    dirs.push("/opt/homebrew/bin".into());
    dirs.push(lookup.path.clone());
    resolve_bin(cmd, &dirs.join(":"), None, lookup.home.as_deref())
}

/// Python truthiness of a JSON value, which `loggedIn` was read with.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// The body of `GET /api/system/claude-auth-status` for a binary that exists: runs
/// `<claude> auth status` and reads the JSON it prints.
pub fn auth_status(cmd: &dyn Cmd, bin: &Path) -> Value {
    let spec = CmdSpec::new(bin)
        .args(["auth", "status"])
        .timeout(STATUS_TIMEOUT);
    let out = match cmd.run(&spec) {
        Ok(out) => out,
        Err(e) => return unparseable(&e.to_string()),
    };
    if out.timed_out {
        return json!({"available": true, "loggedIn": false, "reason": "timeout"});
    }
    let text = out.stdout.trim();
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(data)) => json!({
            "available": true,
            "loggedIn": data.get("loggedIn").is_some_and(truthy),
            "authMethod": data.get("authMethod").cloned().unwrap_or(Value::Null),
            "apiProvider": data.get("apiProvider").cloned().unwrap_or(Value::Null),
            "binary": bin.to_string_lossy(),
        }),
        _ => unparseable(text),
    }
}

fn unparseable(raw: &str) -> Value {
    let raw: String = raw.chars().take(RAW_MAX).collect();
    json!({"available": true, "loggedIn": false, "reason": "unparseable", "raw": raw})
}

/// Start `<claude> auth login --claudeai` detached, with its output appended to `log`.
/// Returns its pid; the command opens the OAuth flow in a browser by itself.
pub fn auth_login(cmd: &dyn Cmd, bin: &Path, log: &Path) -> io::Result<u32> {
    let spec = CmdSpec::new(bin).args(["auth", "login", "--claudeai"]);
    Ok(cmd.spawn_detached(&spec, log)?.pid)
}

#[cfg(test)]
#[path = "claude_auth_tests.rs"]
mod tests;
