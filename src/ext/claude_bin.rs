//! The `claude` binary: where it is (docs/BEHAVIOR.md, B.2.3) and the two auth commands the
//! settings UI uses.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::cmd::{Cmd, CmdSpec};

/// `claude auth status` gets this long.
pub const STATUS_TIMEOUT: Duration = Duration::from_secs(10);
/// Most characters of unparseable output echoed back.
const RAW_MAX: usize = 200;
/// Where the macOS desktop app keeps its bundled CLI, under the home directory.
const MAC_BUNDLE_DIR: &str = "Library/Application Support/Claude/claude-code";

/// Where to look for `claude`.
#[derive(Debug, Clone, Default)]
pub struct ClaudeSearch {
    /// `CLAUDE_BIN`, used when it is an executable file.
    pub env_bin: Option<PathBuf>,
    pub home: Option<PathBuf>,
    /// The `PATH` variable.
    pub path: Option<String>,
    /// Also look in the desktop app's bundle (macOS).
    pub mac_bundle: bool,
}

impl ClaudeSearch {
    /// `CLAUDE_BIN`, the home directory and `PATH` of this process.
    pub fn from_process() -> Self {
        ClaudeSearch {
            env_bin: crate::config::env_var("CLAUDE_BIN").map(PathBuf::from),
            home: directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()),
            path: std::env::var("PATH").ok(),
            mac_bundle: cfg!(target_os = "macos"),
        }
    }

    /// `CLAUDE_BIN` if executable; else `claude` in `~/.local/bin`, `~/.npm-global/bin`,
    /// `/opt/homebrew/bin` and the `PATH` directories, in that order; else, on macOS, the
    /// newest bundle of the desktop app.
    pub fn resolve(&self) -> Option<PathBuf> {
        if let Some(bin) = self.env_bin.as_ref().filter(|b| is_executable(b)) {
            return Some(bin.clone());
        }
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(home) = &self.home {
            dirs.push(home.join(".local/bin"));
            dirs.push(home.join(".npm-global/bin"));
        }
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        if let Some(path) = &self.path {
            dirs.extend(path.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
        }
        if let Some(found) = dirs
            .iter()
            .map(|d| d.join("claude"))
            .find(|c| is_executable(c))
        {
            return Some(found);
        }
        self.bundled()
    }

    fn bundled(&self) -> Option<PathBuf> {
        let root = self.home.as_ref()?.join(MAC_BUNDLE_DIR);
        if !self.mac_bundle {
            return None;
        }
        let mut versions: Vec<String> = std::fs::read_dir(&root)
            .ok()?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        versions.sort_unstable_by(|a, b| b.cmp(a));
        versions
            .iter()
            .map(|v| root.join(v).join("claude.app/Contents/MacOS/claude"))
            .find(|c| is_executable(c))
    }
}

fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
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
#[path = "claude_bin_tests.rs"]
mod tests;
