//! The sweep of review checkouts left by runners that died (docs/BEHAVIOR.md, A.2.3, T-750).
//! A runner killed partway (a load spike, a restart, a reboot) never reaches the end of its
//! run, so the `wt` of its run dir stays registered as a worktree of the project repo. At
//! each start and every 60 s, a `<runs>/<card>/review-*/wt` whose card has no live runner and
//! whose run dir has been quiet for [`QUIET_BEFORE_REMOVAL`] is removed and pruned. Only the
//! runs dir is looked at, so no worker worktree is ever a candidate.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::REVIEW_KEY;
use super::queue::{ReviewService, lock};
use crate::ext::checkout::ReviewGit;
use crate::store::{Result, command_ops};

/// How long a run dir must have gone unchanged before its checkout may be removed, on top
/// of the card having no live runner. The tick keeps the job row of a runner `ps` cannot see
/// until the run is past its deadline and grace, so this only guards what is left: a row
/// finished some other way just as its runner was ending. Twice the longest agent call.
pub const QUIET_BEFORE_REMOVAL: Duration = Duration::from_secs(60 * 60);

/// A review checkout in the runs dir: its card and its `wt` path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    pub card: String,
    pub wt: PathBuf,
}

/// Every `<runs>/<card>/review-*/wt` that exists.
pub fn scan(runs_dir: &Path) -> Vec<Checkout> {
    let mut found = Vec::new();
    let Ok(cards) = fs::read_dir(runs_dir) else {
        return found;
    };
    for card in cards.flatten() {
        let card_dir = card.path();
        if !card_dir.is_dir() {
            continue;
        }
        let name = card.file_name().to_string_lossy().into_owned();
        let Ok(runs) = fs::read_dir(&card_dir) else {
            continue;
        };
        for run in runs.flatten() {
            if !run.file_name().to_string_lossy().starts_with("review-") {
                continue;
            }
            let wt = run.path().join("wt");
            if wt.symlink_metadata().is_ok() {
                found.push(Checkout {
                    card: name.clone(),
                    wt,
                });
            }
        }
    }
    found
}

/// The checkouts whose card is not in `live` (the cards with a runner alive now).
pub fn orphans(found: Vec<Checkout>, live: &HashSet<String>) -> Vec<Checkout> {
    found
        .into_iter()
        .filter(|c| !live.contains(&c.card))
        .collect()
}

/// The run dir of `wt`, its own `wt` and every other entry in it (`runner.log`, the
/// reviews) changed within `quiet` of `now`. An mtime that cannot be read counts as recent.
pub fn recently_active(wt: &Path, now: SystemTime, quiet: Duration) -> bool {
    let Some(run_dir) = wt.parent() else {
        return true;
    };
    let recent = |p: &Path| match fs::symlink_metadata(p).and_then(|m| m.modified()) {
        Ok(t) => now.duration_since(t).map_or(true, |age| age < quiet),
        Err(_) => true,
    };
    if recent(run_dir) {
        return true;
    }
    let Ok(entries) = fs::read_dir(run_dir) else {
        return true;
    };
    entries
        .map(|e| e.map(|e| e.path()))
        .any(|p| p.map_or(true, |p| recent(&p)))
}

/// The project repo a checkout belongs to, from the `.git` file git wrote into it
/// (`gitdir: <repo>/.git/worktrees/<name>`). `None` when the file is missing or not that.
/// A relative gitdir (`worktree.useRelativePaths`, git 2.48+) is relative to the checkout.
pub fn repo_of(wt: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(wt.join(".git")).ok()?;
    let gitdir = Path::new(text.strip_prefix("gitdir:")?.trim());
    let gitdir = if gitdir.is_absolute() {
        gitdir.to_path_buf()
    } else {
        // git wrote it from the real path of the checkout, symlinks resolved.
        let base = fs::canonicalize(wt).unwrap_or_else(|_| wt.to_path_buf());
        lexical(&base.join(gitdir))
    };
    let worktrees = gitdir.parent()?;
    let dot_git = worktrees.parent()?;
    if worktrees.file_name() != Some(OsStr::new("worktrees"))
        || dot_git.file_name() != Some(OsStr::new(".git"))
    {
        return None;
    }
    dot_git.parent().map(Path::to_path_buf)
}

/// `path` with its `.` and `..` parts folded, without reading the disk.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

impl ReviewService {
    /// Remove and prune the review checkouts whose card has no live runner and whose run dir
    /// has been quiet for [`QUIET_BEFORE_REMOVAL`]; the number removed. Nothing is removed
    /// when the job list cannot be read, since then no live runner can be told from a dead
    /// one. A failed remove is logged and tried again by the next sweep.
    pub fn sweep_orphaned_checkouts(&self) -> usize {
        let (live, found) = {
            let _gate = lock(&self.gate);
            match self.live_cards() {
                Ok(live) => (live, scan(&self.cfg.runs_dir)),
                Err(e) => {
                    tracing::warn!("review checkout sweep: could not read the jobs: {e}");
                    return 0;
                }
            }
        };
        let git = ReviewGit::new(&*self.cmd, &self.cfg.runs_dir, Vec::new());
        let now = SystemTime::now();
        let mut removed = 0;
        for c in orphans(found, &live) {
            if recently_active(&c.wt, now, QUIET_BEFORE_REMOVAL) {
                continue;
            }
            let Some(repo) = repo_of(&c.wt) else {
                tracing::warn!(
                    "review checkout {} is not a worktree of a repo: left alone",
                    c.wt.display()
                );
                continue;
            };
            match git.try_remove(&repo, &c.wt) {
                Ok(()) => {
                    removed += 1;
                    tracing::info!(
                        "review checkout {} removed: its run has no runner",
                        c.wt.display()
                    );
                }
                Err(e) => tracing::warn!(
                    "review checkout {} not removed, the next sweep tries again: {e}",
                    c.wt.display()
                ),
            }
        }
        removed
    }

    /// The cards whose runner may be alive: a running job whose child this process holds and
    /// has not ended, or else (after a restart) the one the tick keeps too
    /// ([`ReviewService::runner_may_live`]: a `ps` that failed under load proves nothing).
    fn live_cards(&self) -> Result<HashSet<String>> {
        let rows = self.store.read(|c| command_ops::list_jobs(c, REVIEW_KEY))?;
        Ok(rows
            .into_iter()
            .filter(|r| r.running)
            .filter(|r| {
                let handle = lock(&self.live).get(&r.task_id).cloned();
                match handle {
                    Some(h) => h.poll().is_none(),
                    None => self.runner_may_live(r),
                }
            })
            .map(|r| r.task_id)
            .collect())
    }
}

#[cfg(test)]
#[path = "checkout_sweep_tests.rs"]
mod tests;
