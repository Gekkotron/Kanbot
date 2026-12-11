//! Where a person's comment goes (docs/BEHAVIOR.md, A.1.4 and A.1.8, "Comment
//! wakes"): to the card's running worker, to a worker woken or started for it, nowhere
//! (a note that says why), or into the brief of the worker the queue starts. Pure: the
//! intake and the dispatcher read the board, these functions decide. Also the texts of the
//! machine comments that say what happened.

/// Whether the autopilot runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Autopilot {
    On,
    Off,
    Paused,
}

/// What the intake knows about a commented card.
#[derive(Debug, Clone, Copy)]
pub struct CardFacts<'a> {
    pub status: &'a str,
    pub archived: bool,
    /// Its project is excluded from the autopilot (`KANBAN_AUTOPILOT_EXCLUDE`) or archived.
    pub excluded: bool,
    pub autopilot: Autopilot,
    /// Its newest `workers` row is `running`.
    pub running_worker: bool,
    /// It has a `workers` row: the autopilot has worked on it. A card without one is
    /// worked outside the autopilot (an interactive session), which no comment takes over.
    pub worked_by_autopilot: bool,
    /// It is assigned to `user` (any case): a step only a person does, which no worker is
    /// started for (as the auto-refill, A.1.8).
    pub for_a_person: bool,
}

/// Where the comment goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Queued for a worker: the relay hands it to the running one, or the dispatcher wakes
    /// or starts one.
    Queue,
    /// No worker gets it; the card says why.
    Note(String),
    /// Nothing to do now: the card is in Approved, and the worker the queue starts reads it
    /// in its brief.
    Brief,
}

/// The route of a comment on a card.
pub fn route(f: CardFacts) -> Route {
    let column = match f.status {
        "backlog" => Some("Backlog"),
        "done" => Some("Done"),
        "cancelled" => Some("Cancelled"),
        _ => None,
    };
    if f.archived {
        return Route::Note("the card is archived".into());
    }
    if let Some(column) = column {
        return Route::Note(format!("the card is in {column}"));
    }
    if f.excluded {
        return Route::Note("its project is not run by the autopilot".into());
    }
    if f.status == "approved" {
        return Route::Brief;
    }
    if f.running_worker {
        // Relayed even while the autopilot is off: it goes out once the sync runs again.
        return Route::Queue;
    }
    if f.for_a_person {
        return Route::Note("the card is assigned to a person".into());
    }
    if !f.worked_by_autopilot {
        return Route::Note(NOT_WORKED.into());
    }
    match f.autopilot {
        Autopilot::On => Route::Queue,
        Autopilot::Off => Route::Note("the autopilot is off".into()),
        Autopilot::Paused => Route::Note("automation is paused".into()),
    }
}

/// Why a comment on a card the autopilot never had a worker on wakes nothing.
pub const NOT_WORKED: &str = "the autopilot has not worked on the card";

/// Whether an assignee marks a step only a person does.
pub fn for_a_person(assignee: Option<&str>) -> bool {
    assignee.is_some_and(|a| a.trim().eq_ignore_ascii_case("user"))
}

/// The card's statuses a woken worker leaves for In progress.
pub fn moves_back(status: &str) -> bool {
    matches!(status, "testing" | "uat" | "blocked")
}

/// The note for comments no worker gets.
pub fn noted(reason: &str) -> String {
    format!("💬 noted, no worker woken: {reason}")
}

/// The note for comments that wait for a worker.
pub fn queued(reason: &str) -> String {
    format!("⏳ queued: {reason}; your comment goes to a worker once one can run")
}

/// The comment of a woken worker that got the comment in its conversation.
pub fn woken_sent(worktree: &str) -> String {
    format!("↺ worker woken in {worktree}: your comment was sent to it")
}

/// The comment of a woken worker whose conversation was gone: a new session in the same
/// worktree got the comment.
pub fn woken_launched(worktree: &str) -> String {
    format!(
        "↺ worker woken in {worktree}: a new session in the same worktree and branch got your comment"
    )
}

/// The comment of a woken worker that is busy: the relay hands the comment over at its next
/// idle (and says `↪ sent to the worker` then).
pub fn woken_busy(worktree: &str) -> String {
    format!("↺ worker woken in {worktree}: it gets your comment once it is idle")
}

/// The comment of a worker started for the comment.
pub const STARTED: &str = "▶ new worker started for your comment";

/// How much of the human comments a new worker's brief carries.
pub const BRIEF_COMMENTS_CHARS: usize = 6000;

/// The human comments a brief carries: the newest ones in full while they fit in `budget`
/// characters (the newest one always, cut with `…` when it alone is too long), oldest
/// first, and how many older ones were left out.
pub fn brief_comments(comments: &[String], budget: usize) -> (Vec<String>, usize) {
    let mut kept: Vec<String> = Vec::new();
    let mut used = 0;
    for text in comments.iter().rev() {
        let len = text.chars().count();
        if kept.is_empty() && len > budget {
            let mut cut: String = text.chars().take(budget.saturating_sub(1)).collect();
            cut.push('…');
            kept.push(cut);
            used = budget;
            continue;
        }
        if used + len > budget {
            break;
        }
        used += len;
        kept.push(text.clone());
    }
    let left_out = comments.len() - kept.len();
    kept.reverse();
    (kept, left_out)
}

#[cfg(test)]
#[path = "comment_route_tests.rs"]
mod tests;
