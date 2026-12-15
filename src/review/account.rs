//! The GitHub account a card's review uses (docs/BEHAVIOR.md, B.1.9): its project's own,
//! else `KANBAN_GH_USER`.

use rusqlite::Connection;

use super::queue::ReviewService;
use crate::ext::gh::Gh;
use crate::store::projects;

impl ReviewService {
    /// The account project `project_id`'s cards are reviewed as; `None` when neither the
    /// project nor the board names one.
    pub(super) fn account_of(&self, conn: &Connection, project_id: &str) -> Option<String> {
        let own = projects::gh_user_of(conn, project_id).unwrap_or_else(|e| {
            tracing::warn!("review: GitHub account of {project_id} unreadable: {e}");
            None
        });
        self.cfg.gh_user_for(own.as_deref())
    }

    /// The account project `project_id`'s cards are reviewed as, read on its own.
    pub(super) fn account(&self, project_id: &str) -> Option<String> {
        self.store
            .read(|c| Ok(self.account_of(c, project_id)))
            .unwrap_or_else(|e| {
                tracing::warn!("review: GitHub account of {project_id} unreadable: {e}");
                self.cfg.gh_user.clone()
            })
    }

    /// The account card `task_id` is reviewed as.
    pub(super) fn card_account(&self, task_id: &str) -> Option<String> {
        self.cfg.gh_user_for(self.own_account(task_id).as_deref())
    }

    /// `gh` as card `task_id`'s project's own account when it set one, else as `gh` is;
    /// the token cache stays shared.
    pub(super) fn gh_for_card<'g>(&self, gh: &Gh<'g>, task_id: &str) -> Gh<'g> {
        gh.as_user(self.own_account(task_id).as_deref())
    }

    fn own_account(&self, task_id: &str) -> Option<String> {
        self.store
            .read(|c| projects::gh_user_of_task(c, task_id))
            .unwrap_or_else(|e| {
                tracing::warn!("review: GitHub account of {task_id} unreadable: {e}");
                None
            })
    }
}

#[cfg(test)]
#[path = "account_tests.rs"]
mod tests;
