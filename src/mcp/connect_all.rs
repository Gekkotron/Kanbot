//! The `kanbot connect` command line (docs/BEHAVIOR.md, B.3.5): one directory, every
//! project with a path (`--all`), and the user-level `~/.claude.json` (`--user-config`).
//!
//! One directory is written unless `--dry-run`. `--all` and `--user-config` touch many
//! files, so they only show what they would do until `--apply`.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::connect::{
    ConnectEnv, ConnectError, DEFAULT_ALIAS, Request, absolute, connect, is_kanban_entry,
    read_object, retarget_entry, to_text,
};
use crate::store::{OpenMode, Store, projects};

const USAGE: &str =
    "usage: kanbot connect <dir> --project <id>, or kanbot connect --all and/or --user-config";

/// The flags of `kanbot connect`.
#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    pub dir: Option<PathBuf>,
    pub project: Option<String>,
    pub all: bool,
    pub user_config: bool,
    pub apply: bool,
    pub alias: Option<String>,
    pub actor: Option<String>,
    pub no_claude_md: bool,
    pub dry_run: bool,
}

/// What to print and how to exit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutput {
    pub stdout: String,
    pub stderr: String,
    pub code: u8,
}

impl RunOutput {
    fn error(msg: impl std::fmt::Display) -> Self {
        RunOutput {
            stdout: String::new(),
            stderr: format!("error: {msg}\n"),
            code: 2,
        }
    }
}

fn pretty(v: &Value) -> String {
    format!("{}\n", serde_json::to_string_pretty(v).unwrap_or_default())
}

/// Run the command against the database at `db`.
pub fn run(opts: &RunOptions, db: &Path, env: &ConnectEnv) -> RunOutput {
    if opts.all || opts.user_config {
        if opts.dir.is_some() || opts.project.is_some() {
            return RunOutput::error("--all and --user-config take no directory or --project");
        }
        return batch(opts, db, env);
    }
    let (Some(dir), Some(project)) = (&opts.dir, &opts.project) else {
        return RunOutput::error(USAGE);
    };
    let req = Request {
        dir: dir.clone(),
        project_id: project.clone(),
        db: db.to_path_buf(),
        alias: opts.alias.clone(),
        actor: opts.actor.clone(),
        no_claude_md: opts.no_claude_md,
        dry_run: opts.dry_run,
    };
    match connect(&req, env) {
        Err(e) => RunOutput::error(e),
        Ok(out) => {
            let alias = out.json["alias"].as_str().unwrap_or(DEFAULT_ALIAS);
            let stderr = if opts.dry_run {
                String::new()
            } else {
                format!("\n{}\n", next_steps(&dir.to_string_lossy(), alias))
            };
            RunOutput {
                stdout: pretty(&out.json),
                stderr,
                code: 0,
            }
        }
    }
}

fn next_steps(dir: &str, alias: &str) -> String {
    format!(
        "Next: restart Claude Code in {dir} (or run `claude mcp list`) and approve the \
         '{alias}' server when asked."
    )
}

fn batch(opts: &RunOptions, db: &Path, env: &ConnectEnv) -> RunOutput {
    let dry = opts.dry_run || !opts.apply;
    let mut report = serde_json::Map::new();
    report.insert("dry_run".into(), json!(dry));
    let mut failed = false;
    if opts.all {
        match reconnect_all(opts, db, env, dry) {
            Ok((items, any_failed)) => {
                failed |= any_failed;
                report.insert("projects".into(), Value::Array(items));
            }
            Err(e) => return RunOutput::error(e),
        }
    }
    if opts.user_config {
        match user_config(env, dry) {
            Ok(v) => {
                report.insert("user_config".into(), v);
            }
            Err(e) => {
                failed = true;
                report.insert("user_config".into(), json!({"error": e.to_string()}));
            }
        }
    }
    let stderr = if dry {
        "Dry run: nothing was written. Add --apply to write these changes.\n".to_string()
    } else {
        "Next: restart Claude Code in each connected project (or run `claude mcp list`) and \
         approve the server when asked.\n"
            .to_string()
    };
    RunOutput {
        stdout: pretty(&Value::Object(report)),
        stderr,
        code: if failed { 2 } else { 0 },
    }
}

/// Connect every non-archived project that has a path. A project that fails is reported
/// and the others still run.
fn reconnect_all(
    opts: &RunOptions,
    db: &Path,
    env: &ConnectEnv,
    dry: bool,
) -> Result<(Vec<Value>, bool), ConnectError> {
    let db = absolute(db, env);
    let store =
        Store::open(&db, OpenMode::Existing).map_err(|e| ConnectError::Invalid(e.to_string()))?;
    let all = store
        .read(|c| projects::list(c, false))
        .map_err(|e| ConnectError::Invalid(e.to_string()))?;
    let mut items = Vec::new();
    let mut failed = false;
    for p in all.into_iter().filter(|p| p.path.is_some()) {
        let req = Request {
            dir: PathBuf::from(p.path.unwrap_or_default()),
            project_id: p.id.clone(),
            db: db.clone(),
            alias: opts.alias.clone(),
            actor: opts.actor.clone(),
            no_claude_md: opts.no_claude_md,
            dry_run: dry,
        };
        match connect(&req, env) {
            Ok(out) => {
                let mut item = out.json;
                if let Some(obj) = item.as_object_mut() {
                    obj.insert("changed".into(), json!(out.changed));
                }
                items.push(item);
            }
            Err(e) => {
                failed = true;
                items.push(json!({"project_id": p.id, "error": e.to_string()}));
            }
        }
    }
    Ok((items, failed))
}

/// Rewrite the `agent-kanban` entry of `~/.claude.json` to run kanbot. Its env and every
/// other key stay; nothing is created when the file or the entry is missing. With `dry`
/// the file is only read. A backup is kept next to it before it is replaced.
pub fn user_config(env: &ConnectEnv, dry: bool) -> Result<Value, ConnectError> {
    let Some(home) = &env.home else {
        return Err(ConnectError::Invalid(
            "cannot find the home directory".into(),
        ));
    };
    let path = home.join(".claude.json");
    let mut data = read_object(&path)?;
    let mut rewritten = Vec::new();
    if let Some(servers) = data.get_mut("mcpServers").and_then(Value::as_object_mut)
        && let Some(Value::Object(entry)) = servers.get(DEFAULT_ALIAS)
        && is_kanban_entry(&Value::Object(entry.clone()))
    {
        let updated = retarget_entry(entry, env);
        if &updated != entry {
            servers.insert(DEFAULT_ALIAS.into(), Value::Object(updated));
            rewritten.push(DEFAULT_ALIAS);
        }
    }
    if !dry && !rewritten.is_empty() {
        replace_file(&path, &to_text(&data))
            .map_err(|e| ConnectError::Invalid(format!("{}: {e}", path.display())))?;
    }
    Ok(json!({
        "path": path.to_string_lossy(),
        "changed": !rewritten.is_empty(),
        "rewritten": rewritten,
    }))
}

/// Keep a backup, then replace `path` through a temp file so a crash cannot leave half a
/// file.
fn replace_file(path: &Path, text: &str) -> std::io::Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    std::fs::copy(path, path.with_file_name(format!("{name}.kanbot-backup")))?;
    let tmp = path.with_file_name(format!("{name}.kanbot-tmp"));
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
#[path = "connect_all_tests.rs"]
mod tests;
