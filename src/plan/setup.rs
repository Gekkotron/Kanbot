//! Files written when a project gets a plan source: `PLAN.md` from the template and the
//! CLAUDE.md block (docs/BEHAVIOR.md, B.2.3 and B.4.1).

use std::io;
use std::path::{Path, PathBuf};

use crate::mcp::claude_md::{self, BlockInfo};
use crate::mcp::connect::{DEFAULT_ALIAS, detect_alias, read_object};

const TEMPLATE: &str = include_str!("../../templates/plan.md");

/// Name of the plan file `plan-new` creates.
pub const PLAN_FILE: &str = "PLAN.md";

/// The template for a new PLAN.md.
pub fn render_template(project_name: &str, project_id: &str, board_url: &str) -> String {
    TEMPLATE
        .replace("{project_name}", project_name)
        .replace("{board_url}", board_url.trim_end_matches('/'))
        .replace("{project_id}", project_id)
}

/// Create `PLAN.md` in `dir`; an existing one is left as it is. Returns its path.
pub fn init_plan_md(
    dir: &Path,
    project_name: &str,
    project_id: &str,
    board_url: &str,
) -> io::Result<PathBuf> {
    let path = dir.join(PLAN_FILE);
    if !path.exists() {
        std::fs::write(&path, render_template(project_name, project_id, board_url))?;
    }
    Ok(path)
}

/// The server name the project's `.mcp.json` already uses for a kanban server, else
/// `agent-kanban`.
pub fn alias_for(dir: &Path) -> String {
    read_object(&dir.join(".mcp.json"))
        .ok()
        .and_then(|data| data.get("mcpServers").and_then(|s| s.as_object().cloned()))
        .and_then(|servers| detect_alias(&servers))
        .unwrap_or_else(|| DEFAULT_ALIAS.into())
}

/// A project as the CLAUDE.md block names it.
pub struct BlockProject<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub board_url: &'a str,
}

/// Write the board block into `<dir>/CLAUDE.md` (and a sibling AGENTS.md) listing
/// `plan_files`. Returns the CLAUDE.md path.
pub fn update_claude_md(
    dir: &Path,
    project: &BlockProject,
    plan_files: &[String],
) -> io::Result<PathBuf> {
    let claude = dir.join("CLAUDE.md");
    let alias = alias_for(dir);
    let info = BlockInfo {
        project_id: project.id,
        project_name: project.name,
        alias: &alias,
        board_url: project.board_url,
        plan_files,
    };
    claude_md::update(&claude, &info)?;
    Ok(claude)
}

#[cfg(test)]
#[path = "setup_tests.rs"]
mod tests;
