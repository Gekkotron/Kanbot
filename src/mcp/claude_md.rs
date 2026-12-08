//! The "Kanban board" block of CLAUDE.md (and a sibling AGENTS.md): rendered from
//! `templates/claude-md-block.md` and kept between two markers so it can be rewritten.

use std::io;
use std::path::{Path, PathBuf};

pub const MARKER: &str = "<!-- KANBAN-BOARD-BLOCK -->";
const END_MARKER: &str = "<!-- KANBAN-BOARD-BLOCK --> end";
const TEMPLATE: &str = include_str!("../../templates/claude-md-block.md");

/// The values the template is filled with.
pub struct BlockInfo<'a> {
    pub project_id: &'a str,
    pub project_name: &'a str,
    pub alias: &'a str,
    /// The board's base URL; a trailing slash is dropped.
    pub board_url: &'a str,
    /// Plan files that were imported when the project was connected.
    pub plan_files: &'a [String],
}

/// The block, ending with a newline.
pub fn render(info: &BlockInfo) -> String {
    let board_url = info.board_url.trim_end_matches('/');
    let note = plan_note(info.plan_files);
    let mut out = String::with_capacity(TEMPLATE.len() + 256);
    let mut rest = TEMPLATE;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let Some(close) = rest.find('}') else { break };
        let value = match &rest[1..close] {
            "project_name" => Some(info.project_name),
            "project_id" => Some(info.project_id),
            "alias" => Some(info.alias),
            "board_url" => Some(board_url),
            "plan_note" => Some(note.as_str()),
            _ => None,
        };
        match value {
            Some(v) => {
                out.push_str(v);
                rest = &rest[close + 1..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn plan_note(files: &[String]) -> String {
    if files.is_empty() {
        return String::new();
    }
    let names: Vec<String> = files.iter().map(|f| format!("`{f}`")).collect();
    format!(
        "\n{} {} imported into the board once, when connected. Editing it does not update the \
         board — create cards with `kanban_create`.\n",
        names.join(", "),
        if files.len() == 1 { "was" } else { "were" }
    )
}

/// Put `block` into `path`: replace the existing block, else append it after a blank line,
/// else create the file. A start marker without an end marker is left alone rather than
/// risk swallowing text around it.
pub fn write_block(path: &Path, block: &str) -> io::Result<()> {
    if !path.exists() {
        return std::fs::write(path, block);
    }
    let existing = std::fs::read_to_string(path)?;
    let updated = if existing.contains(MARKER) {
        replace_block(&existing, block)
    } else {
        let sep = if existing.ends_with('\n') { "" } else { "\n" };
        format!("{existing}{sep}\n{block}")
    };
    std::fs::write(path, updated)
}

/// Replace from the first start marker to the first end marker after it (and one newline).
fn replace_block(existing: &str, block: &str) -> String {
    for (start, _) in existing.match_indices(MARKER) {
        let from = start + MARKER.len();
        if let Some(rel) = existing[from..].find(END_MARKER) {
            let mut end = from + rel + END_MARKER.len();
            if existing[end..].starts_with('\n') {
                end += 1;
            }
            return format!("{}{block}{}", &existing[..start], &existing[end..]);
        }
    }
    existing.to_string()
}

/// Write the block into `claude_md` and into a sibling AGENTS.md when there is one.
/// Returns the files written.
pub fn update(claude_md: &Path, info: &BlockInfo) -> io::Result<Vec<PathBuf>> {
    let block = render(info);
    write_block(claude_md, &block)?;
    let mut written = vec![claude_md.to_path_buf()];
    let agents = claude_md.with_file_name("AGENTS.md");
    if agents.exists() {
        write_block(&agents, &block)?;
        written.push(agents);
    }
    Ok(written)
}

#[cfg(test)]
#[path = "claude_md_tests.rs"]
mod tests;
