//! Removing a review checkout (docs/BEHAVIOR.md, A.2.3 step 8): at the end of a run, and
//! from the sweep of checkouts whose runner died (T-750).

use std::path::Path;

use super::{ReviewGit, checked};

impl ReviewGit<'_> {
    /// Remove the worktree and prune. A failure is logged with git's message: the checkout
    /// stays registered until the next sweep of the runs dir tries again (T-750).
    pub fn remove(&self, repo: &Path, wt: &Path) {
        if let Err(e) = self.try_remove(repo, wt) {
            tracing::warn!("review checkout {} not removed: {e}", wt.display());
        }
    }

    /// `git worktree remove --force` then `prune`, both always run: the first failure's git
    /// message, else `Ok`.
    pub fn try_remove(&self, repo: &Path, wt: &Path) -> Result<(), String> {
        let wt_arg = wt.to_string_lossy().into_owned();
        let removed = checked(
            &["worktree", "remove"],
            self.git(repo, &["worktree", "remove", "--force", &wt_arg]),
        );
        let pruned = checked(
            &["worktree", "prune"],
            self.git(repo, &["worktree", "prune"]),
        );
        removed.and(pruned).map(drop)
    }
}
