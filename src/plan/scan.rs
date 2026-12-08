//! The scan for plan-file candidates (docs/BEHAVIOR.md, B.2.4).

use std::path::Path;
use std::sync::LazyLock;
use std::time::UNIX_EPOCH;

use regex::{Regex, RegexBuilder};
use serde::Serialize;

/// Directories searched, not recursively; `""` is the root.
const SEARCH_DIRS: [&str; 6] = ["", "docs", "notes", "plans", ".claude", "tasks"];
/// Most candidates returned.
pub const MAX_CANDIDATES: usize = 30;
/// Added to the priority of a file outside the root; a file nobody recognizes gets 50 in
/// the root and 80 elsewhere.
const SUBDIR_PENALTY: i64 = 30;
const UNKNOWN_PRIO: i64 = 50;

/// A Markdown file that may be a plan.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Candidate {
    /// Path relative to the scanned root.
    pub file: String,
    pub size: u64,
    /// Modification time, seconds since the epoch.
    pub modified: f64,
    /// Lower is a likelier plan.
    pub prio: i64,
}

/// File-name patterns, in the order they are tried (the first match wins).
static PRIORITIES: LazyLock<Vec<(Regex, i64)>> = LazyLock::new(|| {
    let table = [
        (r"^(project[-_]?)?plan\b", 1),
        (r"^backlog\b", 2),
        (r"^tasks?\b", 3),
        (r"^todo\b", 3),
        (r"^roadmap\b", 4),
        (r"\b(plan|backlog|tasks?|todo|roadmap)\b", 5),
        (r"^claude\b", 7),
        (r"^agents?\b", 8),
        (r"^readme\b", 9),
    ];
    table
        .into_iter()
        .map(|(p, n)| {
            let re = RegexBuilder::new(p).case_insensitive(true).build();
            (re.expect("static pattern"), n)
        })
        .collect()
});

/// Priority of a file name (with extension) found in the root or in a subdirectory.
pub fn file_prio(name: &str, in_root: bool) -> i64 {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    let base = PRIORITIES
        .iter()
        .find(|(re, _)| re.is_match(stem))
        .map_or(UNKNOWN_PRIO, |(_, n)| *n);
    if in_root { base } else { base + SUBDIR_PENALTY }
}

/// The `.md`/`.markdown` files (not dotfiles) of the search directories under `root`,
/// likeliest plan first, at most [`MAX_CANDIDATES`].
pub fn scan(root: &Path) -> Vec<Candidate> {
    let mut out = Vec::new();
    for sub in SEARCH_DIRS {
        let dir = if sub.is_empty() {
            root.to_path_buf()
        } else {
            root.join(sub)
        };
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if name.starts_with('.') || !(ext == "md" || ext == "markdown") {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0.0, |d| d.as_secs_f64());
            let file = if sub.is_empty() {
                name.clone()
            } else {
                format!("{sub}/{name}")
            };
            out.push(Candidate {
                file,
                size: meta.len(),
                modified,
                prio: file_prio(&name, sub.is_empty()),
            });
        }
    }
    out.sort_by(|a, b| {
        a.prio
            .cmp(&b.prio)
            .then(b.modified.total_cmp(&a.modified))
            .then_with(|| a.file.cmp(&b.file))
    });
    out.truncate(MAX_CANDIDATES);
    out
}

#[cfg(test)]
#[path = "scan_tests.rs"]
mod tests;
