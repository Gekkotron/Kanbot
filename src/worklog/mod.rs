//! A worker's log: the timestamped messages and tool calls of its Claude Code sessions
//! (docs/BEHAVIOR.md, A.3.4). Read-only, no subprocess.
//!
//! Claude Code writes each session to `<claude dir>/projects/<folder>/<session>.jsonl`,
//! where `<folder>` is the working directory with every non-alphanumeric char turned into
//! `-`. A worker resumed after its agent was lost has several sessions in its worktree, so
//! every session file is read and the entries are merged by time.

pub mod parse;

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::config::expand_home;
use crate::domain::time::parse_iso;
pub use parse::{Entry, Kind, Role};

/// The entries kept, oldest first, and how many there were before the limit.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Log {
    /// Short ids of the sessions with at least one entry, in order of their first entry.
    pub sessions: Vec<String>,
    pub entries: Vec<Entry>,
    /// Entries since the start, before keeping only the newest ones.
    pub total: usize,
}

/// Where Claude Code keeps its data: `CLAUDE_CONFIG_DIR` (home expanded), else
/// `~/.claude`.
pub fn claude_dir(env: impl Fn(&str) -> Option<String>, home: Option<&Path>) -> Option<PathBuf> {
    match env("CLAUDE_CONFIG_DIR").filter(|v| !v.trim().is_empty()) {
        Some(d) => Some(expand_home(d.trim(), home)),
        None => home.map(|h| h.join(".claude")),
    }
}

/// Claude Code's folder name for a working directory.
pub fn folder_name(worktree: &str) -> String {
    worktree
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The folder holding the session files of `worktree`.
pub fn transcript_dir(claude_dir: &Path, worktree: &str) -> PathBuf {
    claude_dir.join("projects").join(folder_name(worktree))
}

/// The newest `limit` entries of `worktree`'s sessions at or after `since` (stored time
/// format). No transcript folder is an empty log.
pub fn read(claude_dir: &Path, worktree: &str, since: &str, limit: usize) -> io::Result<Log> {
    let dir = transcript_dir(claude_dir, worktree);
    let listing = match fs::read_dir(&dir) {
        Ok(l) => l,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Log::default()),
        Err(e) => return Err(e),
    };
    let since_time = parse_iso(since).map(SystemTime::from);
    let mut files: Vec<PathBuf> = Vec::new();
    for item in listing {
        let item = item?;
        let path = item.path();
        let meta = item.metadata()?;
        if !meta.is_file() || path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        // A file last written before the start holds nothing from this worker.
        if let (Some(since), Ok(modified)) = (since_time, meta.modified())
            && modified < since
        {
            continue;
        }
        files.push(path);
    }
    files.sort();
    let mut entries = Vec::new();
    for path in &files {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let session: String = stem.chars().take(8).collect();
        read_file(path, &session, since, &mut entries)?;
    }
    entries.sort_by(|a, b| a.at.cmp(&b.at));
    let mut sessions: Vec<String> = Vec::new();
    for e in &entries {
        if !sessions.contains(&e.session) {
            sessions.push(e.session.clone());
        }
    }
    let total = entries.len();
    let entries = entries.split_off(total.saturating_sub(limit));
    Ok(Log {
        sessions,
        entries,
        total,
    })
}

/// Append the entries of one session file at or after `since`.
fn read_file(path: &Path, session: &str, since: &str, out: &mut Vec<Entry>) -> io::Result<()> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 {
            return Ok(());
        }
        let Ok(raw) = std::str::from_utf8(&buf) else {
            continue;
        };
        if !parse::may_hold_message(raw) {
            continue;
        }
        out.extend(
            parse::parse_line(raw.trim_end(), session)
                .into_iter()
                .filter(|e| e.at.as_str() >= since),
        );
    }
}

#[cfg(test)]
#[path = "read_tests.rs"]
mod tests;
