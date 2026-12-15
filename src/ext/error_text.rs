//! The text of a failed external command, cut for a card comment or a log line (T-673).
//!
//! git redraws its progress with `\r` (`Updating files:  39%`), so the head of its stderr is
//! often progress, and the cause sits on a later line. [`error_detail`] drops the progress
//! and keeps the lines that say what failed: `fatal:`/`error:` (any case) first, then the
//! latest lines that still fit in 200 characters.

use std::sync::OnceLock;

use regex::Regex;

/// The longest text [`error_detail`] returns, in characters.
pub const CAP: usize = 200;

/// A progress segment: `Updating files:  39% (352/900)`, `Filtering content: 100%`,
/// `remote: Counting objects: 50%`.
fn progress() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(remote: )?[A-Za-z][A-Za-z ]*:\s*\d{1,3}%").expect("progress regex")
    })
}

/// A line git or a tool prints for the failure itself: `fatal:`/`error:` in any case, so a
/// Rust-style `Error: ...` head line from `se` stays too (T-679).
fn is_priority(seg: &str) -> bool {
    ["fatal:", "error:"].iter().any(|p| {
        seg.get(..p.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(p))
    })
}

/// The detail of a failed command's stderr, at most [`CAP`] characters, one line.
///
/// Short text without progress comes back trimmed and otherwise unchanged. Otherwise the
/// progress segments go, the `fatal:`/`error:` lines stay, and the latest other lines are
/// added while they fit (an early `Preparing ...` line is what gets dropped). A single line
/// over the cap keeps its head, as it always did.
pub fn error_detail(raw: &str) -> String {
    let trimmed = raw.trim();
    let segs: Vec<&str> = raw
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let kept: Vec<&str> = segs
        .iter()
        .copied()
        .filter(|s| !progress().is_match(s))
        .collect();
    if kept.len() == segs.len() && !raw.contains('\r') && trimmed.chars().count() <= CAP {
        return trimmed.to_string();
    }
    if kept.is_empty() {
        // Progress only: the state it reached is the best there is.
        return cut(segs.last().copied().unwrap_or(""));
    }
    let n = kept.len();
    let mut keep = vec![false; n];
    keep[n - 1] = true;
    for (i, seg) in kept.iter().enumerate() {
        keep[i] |= is_priority(seg);
    }
    for i in (0..n - 1).rev() {
        if keep[i] {
            continue;
        }
        keep[i] = true;
        if render(&kept, &keep).chars().count() > CAP {
            keep[i] = false;
        }
    }
    cut(&render(&kept, &keep))
}

/// The kept segments, in their order, joined on one line.
fn render(kept: &[&str], keep: &[bool]) -> String {
    kept.iter()
        .zip(keep)
        .filter(|(_, k)| **k)
        .map(|(s, _)| *s)
        .collect::<Vec<_>>()
        .join("; ")
}

fn cut(text: &str) -> String {
    text.chars().take(CAP).collect()
}

/// The stderr of a `git worktree add` that a missing git-lfs filter broke (T-672): the
/// `Preparing` line, `Updating files:` progress git rewrites with `\r`, then the error.
#[cfg(test)]
pub(crate) const T672_STDERR: &str = "Preparing worktree (new branch 'fix/x')\n\
Updating files:   0% (1/900)\rUpdating files:  12% (110/900)\rUpdating files:  39% (352/900)\r\
git-lfs filter-process: git-lfs: command not found\n\
error: external filter 'git-lfs filter-process' failed\n\
fatal: could not smudge 'app/src/main/assets/model.bin'\n";

#[cfg(test)]
#[path = "error_text_tests.rs"]
mod tests;
