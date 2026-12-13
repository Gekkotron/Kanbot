//! A worker's log: the timestamped messages and tool calls of its Claude Code sessions
//! (docs/BEHAVIOR.md, A.3.4). Read-only, no subprocess.
//!
//! Claude Code writes each session to `<claude dir>/projects/<folder>/<session>.jsonl`,
//! where `<folder>` is the working directory with every non-alphanumeric char turned into
//! `-`. A worker resumed after its agent was lost has several sessions in its worktree, so
//! every session file is read, from its end and only as far as needed (`Caps`), and the
//! entries are merged by time.

pub mod parse;
mod tail;

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::config::expand_home;
use crate::domain::time::parse_iso;
pub use parse::{Entry, Kind, Role};
use tail::Tail;

/// The entries kept, oldest first, and how many there were before the limit.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Log {
    /// Short ids of the sessions with at least one entry, in order of their first entry.
    pub sessions: Vec<String>,
    pub entries: Vec<Entry>,
    /// Entries since the start, before keeping only the newest ones; when `partial`, only
    /// those in the part of the files that was read.
    pub total: usize,
    /// A session file was not read back to its start, so older entries were not counted.
    pub partial: bool,
    /// Bytes read from the session files.
    pub bytes_read: u64,
}

/// How much of the session files one read may take.
#[derive(Debug, Clone, Copy)]
pub struct Caps {
    /// Bytes read backwards at a time.
    pub chunk: usize,
    /// A longer line is skipped.
    pub max_line: usize,
    /// Past this many bytes, a file stops once it has `limit` entries: smaller logs are
    /// read and counted in full.
    pub count_bytes: u64,
    /// No more than this many bytes are read, entries found or not.
    pub max_bytes: u64,
}

impl Caps {
    pub const DEFAULT: Caps = Caps {
        chunk: 64 * 1024,
        max_line: 2 * 1024 * 1024,
        count_bytes: 4 * 1024 * 1024,
        max_bytes: 32 * 1024 * 1024,
    };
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
    let files = list(&transcript_dir(claude_dir, worktree), since)?;
    read_files(&files, since, limit, Caps::DEFAULT)
}

/// A session file and when it was last written.
struct Listed {
    path: PathBuf,
    modified: Option<SystemTime>,
}

/// The `*.jsonl` files of `dir` last written at or after `since`, by name. A file that
/// disappears while listed is left out.
fn list(dir: &Path, since: &str) -> io::Result<Vec<Listed>> {
    let listing = match fs::read_dir(dir) {
        Ok(l) => l,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let since_time = parse_iso(since).map(SystemTime::from);
    let mut files: Vec<Listed> = Vec::new();
    for item in listing {
        let (path, meta) = match item.and_then(|i| Ok((i.path(), i.metadata()?))) {
            Ok(found) => found,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if !meta.is_file() || path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        // A file last written before the start holds nothing from this worker.
        if let (Some(since), Ok(modified)) = (since_time, meta.modified())
            && modified < since
        {
            continue;
        }
        let modified = meta.modified().ok();
        files.push(Listed { path, modified });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// What one session file gave.
struct FileLog {
    session: String,
    /// Its newest `limit` entries, oldest first.
    kept: Vec<Entry>,
    count: usize,
    /// The time of its oldest entry read.
    first: Option<String>,
}

/// Merge the newest `limit` entries of `files` (read from their end) by time. The files
/// last written are read first, so an old long session cannot use up the caps.
fn read_files(files: &[Listed], since: &str, limit: usize, caps: Caps) -> io::Result<Log> {
    let mut log = Log::default();
    let mut by_age: Vec<usize> = (0..files.len()).collect();
    by_age.sort_by(|a, b| files[*b].modified.cmp(&files[*a].modified));
    let mut found: Vec<(usize, FileLog)> = Vec::new();
    for i in by_age {
        let path = &files[i].path;
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let session: String = stem.chars().take(8).collect();
        if let Some(f) = read_file(path, session, since, limit, caps, &mut log)? {
            found.push((i, f));
        }
    }
    // Merged in name order, so that equal times keep it.
    found.sort_by_key(|(i, _)| *i);
    let found: Vec<FileLog> = found.into_iter().map(|(_, f)| f).collect();
    // A session is listed at its oldest entry; equal times keep the file order.
    let mut order: Vec<(&str, &str)> = found
        .iter()
        .filter_map(|f| Some((f.first.as_deref()?, f.session.as_str())))
        .collect();
    order.sort_by(|a, b| a.0.cmp(b.0));
    for (_, session) in order {
        if !log.sessions.iter().any(|s| s == session) {
            log.sessions.push(session.to_string());
        }
    }
    log.total = found.iter().map(|f| f.count).sum();
    let mut entries: Vec<Entry> = found.into_iter().flat_map(|f| f.kept).collect();
    entries.sort_by(|a, b| a.at.cmp(&b.at));
    log.entries = entries.split_off(entries.len().saturating_sub(limit));
    Ok(log)
}

/// The entries of one session file at or after `since`, read from its end until it has
/// `limit` of them and the caps say stop. A file gone since the listing gives `None`.
fn read_file(
    path: &Path,
    session: String,
    since: &str,
    limit: usize,
    caps: Caps,
    log: &mut Log,
) -> io::Result<Option<FileLog>> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut tail = Tail::new(file, caps.chunk, caps.max_line)?;
    let mut f = FileLog {
        session,
        kept: Vec::new(),
        count: 0,
        first: None,
    };
    let start_bytes = log.bytes_read;
    loop {
        let read = start_bytes + tail.bytes_read();
        if read >= caps.max_bytes || (f.kept.len() >= limit && read >= caps.count_bytes) {
            log.partial |= !tail.at_start();
            break;
        }
        let Some(line) = tail.next_line()? else {
            break;
        };
        let Ok(raw) = std::str::from_utf8(&line) else {
            continue;
        };
        if !parse::may_hold_message(raw) {
            continue;
        }
        let mut new: Vec<Entry> = parse::parse_line(raw.trim_end(), &f.session)
            .into_iter()
            .filter(|e| e.at.as_str() >= since)
            .collect();
        // Going back, a line's entries come before the newer ones already kept.
        for e in new.drain(..).rev() {
            f.count += 1;
            if f.first.as_ref().is_none_or(|t| e.at <= *t) {
                f.first = Some(e.at.clone());
            }
            f.kept.push(e);
        }
        // Kept bounded: an out-of-order line must not push out a newer entry (T-586).
        if f.kept.len() > 2 * limit {
            keep_newest(&mut f.kept, limit);
        }
    }
    log.bytes_read = start_bytes + tail.bytes_read();
    keep_newest(&mut f.kept, limit);
    f.kept.reverse();
    Ok(Some(f))
}

/// Keeps the `limit` newest entries by time, `kept` being in reverse file order: the sort is
/// stable, so equal times keep their file order.
fn keep_newest(kept: &mut Vec<Entry>, limit: usize) {
    kept.sort_by(|a, b| b.at.cmp(&a.at));
    kept.truncate(limit);
}

#[cfg(test)]
#[path = "read_tests.rs"]
mod tests;
