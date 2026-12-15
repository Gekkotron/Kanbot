//! The sync's PR and CI lookup (docs/BEHAVIOR.md, A.1.3 step 5), and the one that cannot
//! succeed: when the board's GitHub account cannot see the card's repository, the sync tries
//! again only hourly, logs once per try and comments on the card once. The merged-PR sweep
//! (`review/merged.rs`) shares that record: the memo's `pr_denied`.

use std::path::Path;

use rusqlite::Connection;

use super::pr::{PrSources, known_pr_url, resolve_pr_url};
use super::{Ctx, es};
use crate::domain::actor::SYNC_ACTOR;
use crate::domain::ci::ci_state;
use crate::domain::time::parse_iso;
use crate::ext::gh::Gh;
use crate::ext::git;
use crate::store::tasks::Task;
use crate::store::worker_sync::{self, SyncMemo};
use crate::store::workers::Worker;
use crate::store::{self, projects, task_ops};

/// Seconds between two lookups once the repository was found invisible.
pub const RETRY_SECS: i64 = 3600;

/// Whether a `gh` error says the repository is not visible to the account: GraphQL
/// `Could not resolve to a Repository`, or HTTP 404 / 403 (a 403 rate limit excepted, it
/// passes).
pub fn is_repo_denied(err: &str) -> bool {
    let lower = err.to_lowercase();
    if lower.contains("could not resolve to a repository") || lower.contains("http 404") {
        return true;
    }
    lower.contains("http 403") && !lower.contains("rate limit")
}

/// Whether the lookup runs this pass: always, unless the repository was found invisible
/// less than [`RETRY_SECS`] ago. An unreadable time counts as due.
pub fn lookup_due(denied_at: Option<&str>, now: &str) -> bool {
    let (Some(at), Some(now)) = (denied_at.and_then(parse_iso), parse_iso(now)) else {
        return true;
    };
    (now - at).num_seconds() >= RETRY_SECS
}

/// The account a lookup was refused as: the board's default (`KANBAN_GH_USER`, maybe
/// unset) or the card's project's own (docs/BEHAVIOR.md, B.1.9), which overrides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Account<'a> {
    Board(Option<&'a str>),
    Project(&'a str),
}

/// The one card comment of a denied episode, for the board's account `gh_user`.
pub fn comment(gh_user: Option<&str>, err: &str) -> String {
    comment_as(Account::Board(gh_user), err)
}

/// The one card comment of a denied episode: the fix it suggests is the setting that picked
/// the account (a project's own account overrides `KANBAN_GH_USER`, so that one is no help).
pub fn comment_as(account: Account<'_>, err: &str) -> String {
    let (who, setting) = match account {
        Account::Board(None) => (
            "The board's GitHub account".to_string(),
            "run the board with KANBAN_GH_USER set to",
        ),
        Account::Board(Some(u)) => (
            format!("The board's GitHub account ({u})"),
            "run the board with KANBAN_GH_USER set to",
        ),
        Account::Project(u) => (
            format!("This project's GitHub account ({u})"),
            "set the project's GitHub account (in its settings) to",
        ),
    };
    format!(
        "⚠ {who} cannot see this card's repository, so the sync cannot follow its PR and \
         CI. gh said: {err}\n\nTo fix it, give that account access to the repository, or \
         {setting} an account that can see it. Until then the sync tries again once an hour."
    )
}

/// Which account `gh_user` is for card `task_id`: its project's own when the project set
/// that one, else the board's.
fn account_of<'a>(
    conn: &Connection,
    task_id: &str,
    gh_user: Option<&'a str>,
) -> store::Result<Account<'a>> {
    let own = projects::gh_user_of_task(conn, task_id)?;
    Ok(match gh_user {
        Some(u) if own.as_deref() == Some(u) => Account::Project(u),
        _ => Account::Board(gh_user),
    })
}

/// Record that the account was refused the card's repository at `now`: the memo's
/// `pr_denied` restarts the hour (a card without a memo gets one). The first refusal of an
/// episode (no denial on record) also comments once, as `actor`. Returns whether it
/// commented.
pub fn record_denial(
    conn: &Connection,
    task_id: &str,
    now: &str,
    gh_user: Option<&str>,
    err: &str,
    actor: &str,
) -> store::Result<bool> {
    let mut memo = worker_sync::get(conn, task_id)?.unwrap_or_else(|| SyncMemo {
        task_id: task_id.into(),
        ..Default::default()
    });
    let first = memo.pr_denied.is_none();
    if first {
        let text = comment_as(account_of(conn, task_id, gh_user)?, err);
        task_ops::comment(conn, task_id, &text, actor)?;
    }
    memo.pr_denied = Some(now.into());
    worker_sync::put(conn, &memo)?;
    Ok(first)
}

/// Forget the card's denial: a lookup worked.
pub fn clear_denial(conn: &Connection, task_id: &str) -> store::Result<()> {
    match worker_sync::get(conn, task_id)? {
        Some(mut memo) if memo.pr_denied.is_some() => {
            memo.pr_denied = None;
            worker_sync::put(conn, &memo)
        }
        _ => Ok(()),
    }
}

/// What the lookup leaves for this pass: the PR, its number, the CI state, and when the
/// repository was last found invisible (`None` once it is seen).
pub struct Found {
    pub url: Option<String>,
    pub number: Option<i64>,
    pub ci: String,
    pub denied: Option<String>,
}

/// The card's PR and CI. A `gh` error keeps the memo's last known values; a denial also
/// spaces the next try by [`RETRY_SECS`] and, the first time, comments on the card. `Err`
/// only when the board cannot be written.
pub fn lookup(
    ctx: &Ctx,
    gh: &Gh,
    w: &Worker,
    card: &Task,
    memo: &SyncMemo,
    now: &str,
) -> Result<Found, String> {
    let last = |denied: Option<String>| Found {
        url: memo.pr_url.clone(),
        number: memo.pr_number,
        ci: memo.ci.clone().unwrap_or_else(|| "none".into()),
        denied,
    };
    if !lookup_due(memo.pr_denied.as_deref(), now) {
        return Ok(last(memo.pr_denied.clone()));
    }
    match pr_and_ci(ctx, gh, w, card) {
        Ok((url, number, ci)) => Ok(Found {
            url,
            number,
            ci,
            denied: None,
        }),
        Err(e) if is_repo_denied(&e) => {
            tracing::warn!(
                "sync: {}: PR lookup failed, the GitHub account cannot see the repository; \
                 next try in 1 h: {e}",
                w.task_id
            );
            let user = gh.user();
            ctx.store
                .write(|tx| record_denial(tx, &w.task_id, now, user, &e, SYNC_ACTOR))
                .map_err(es)?;
            Ok(last(Some(now.to_string())))
        }
        Err(e) => {
            tracing::warn!(
                "sync: {}: PR lookup failed, keeping last known: {e}",
                w.task_id
            );
            Ok(last(memo.pr_denied.clone()))
        }
    }
}

/// Branch names shared by the whole repo, whatever its target branch: a PR whose head is one
/// of them is a release PR, never a card's.
const SHARED_BRANCHES: [&str; 3] = ["main", "master", "develop"];

/// Whether a branch checked out in `wt` is the repo's, not a worker's: one of
/// [`SHARED_BRANCHES`], or the repo's target branch (`origin/HEAD`, asked only for a branch
/// that is not the recorded `workers.branch`).
fn is_shared_branch(ctx: &Ctx, wt: &Path, branch: &str, recorded: Option<&str>) -> bool {
    if recorded == Some(branch) {
        return false;
    }
    SHARED_BRANCHES.contains(&branch)
        || git::target_branch(&*ctx.cmd, &ctx.cfg.tool_path(), wt) == branch
}

/// The branches to look a PR up by, in order: the one checked out in the worktree (a worker
/// may have switched to a branch of its own; skipped when git fails, `HEAD` is detached or
/// it is a shared branch, whose PR is the repo's release PR), then the recorded
/// `workers.branch` (the PR may have been opened there before the switch). Empty names and
/// repeats are dropped.
fn lookup_branches(ctx: &Ctx, w: &Worker) -> Vec<String> {
    let checked_out = w
        .worktree
        .as_deref()
        .filter(|wt| !wt.is_empty())
        .map(Path::new)
        .and_then(|wt| {
            git::current_branch(&*ctx.cmd, &ctx.cfg.tool_path(), wt)
                .ok()
                .filter(|b| b != "HEAD" && !is_shared_branch(ctx, wt, b, w.branch.as_deref()))
        });
    let mut out: Vec<String> = Vec::new();
    for b in checked_out.into_iter().chain(w.branch.clone()) {
        if !b.is_empty() && !out.contains(&b) {
            out.push(b);
        }
    }
    out
}

/// The PR of a card and its CI: the URL, the number and the state.
fn pr_and_ci(
    ctx: &Ctx,
    gh: &Gh,
    w: &Worker,
    card: &Task,
) -> Result<(Option<String>, Option<i64>, String), String> {
    let src = PrSources {
        worker_pr: w.pr.as_deref(),
        links: &card.links,
        agent_pr: card.agent.as_ref().and_then(|a| a.pr_url.as_deref()),
    };
    let worktree = Path::new(w.worktree.as_deref().unwrap_or_default());
    let mut url = known_pr_url(&src);
    // git and `gh pr list` run only when no PR is known yet and the worktree is still on
    // disk (a deleted one would fail every pass); the first branch with a PR wins
    if url.is_none() && worktree.is_dir() {
        for b in lookup_branches(ctx, w) {
            url = resolve_pr_url(&src, Some((gh, worktree, &b)))?;
            if url.is_some() {
                break;
            }
        }
    }
    let Some(u) = &url else {
        return Ok((None, None, "none".into()));
    };
    Ok(match gh.pr_view(u)? {
        Some(view) => (url.clone(), view.number, ci_state(&view.checks).into()),
        None => (url.clone(), None, "none".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRAPHQL: &str = "gh pr view failed: GraphQL: Could not resolve to a Repository with \
                           the name 'org/repo'. (repository)";

    #[test]
    fn repository_visibility_errors_are_permanent() {
        assert!(is_repo_denied(GRAPHQL));
        assert!(is_repo_denied(
            "gh pr list failed: HTTP 404: Not Found (https://api.github.com/...)"
        ));
        assert!(is_repo_denied(
            "gh pr view failed: HTTP 403: Resource not accessible by integration"
        ));
    }

    #[test]
    fn other_errors_are_not() {
        assert!(!is_repo_denied("gh not runnable (no such file)"));
        assert!(!is_repo_denied(
            "gh pr view failed: error connecting to api.github.com"
        ));
        assert!(!is_repo_denied("gh pr view failed: HTTP 502: Bad Gateway"));
        assert!(!is_repo_denied(
            "gh pr view failed: HTTP 403: API rate limit exceeded for user ID 1."
        ));
        assert!(!is_repo_denied("gh gave bad JSON: EOF"));
    }

    #[test]
    fn the_lookup_waits_an_hour_after_a_denial() {
        let at = "2026-12-10T10:00:00+00:00";
        assert!(lookup_due(None, at));
        assert!(!lookup_due(Some(at), at));
        assert!(!lookup_due(Some(at), "2026-12-10T10:59:59+00:00"));
        assert!(lookup_due(Some(at), "2026-12-10T11:00:00+00:00"));
        assert!(lookup_due(Some("garbage"), at));
    }

    #[test]
    fn the_comment_names_the_account_the_error_and_the_fix() {
        let c = comment(Some("bot"), GRAPHQL);
        assert!(
            c.starts_with("⚠ The board's GitHub account (bot) cannot see"),
            "{c}"
        );
        assert!(c.contains("Could not resolve to a Repository with the name 'org/repo'"));
        assert!(c.contains("give that account access"));
        assert!(c.contains("KANBAN_GH_USER"));
        assert!(comment(None, GRAPHQL).starts_with("⚠ The board's GitHub account cannot see"));
        assert_eq!(
            comment(Some("bot"), "E"),
            "⚠ The board's GitHub account (bot) cannot see this card's repository, so the sync \
             cannot follow its PR and CI. gh said: E\n\nTo fix it, give that account access to \
             the repository, or run the board with KANBAN_GH_USER set to an account that can \
             see it. Until then the sync tries again once an hour."
        );
    }

    #[test]
    fn a_project_account_comment_points_at_the_project_setting() {
        let c = comment_as(Account::Project("alt"), GRAPHQL);
        assert!(
            c.starts_with("⚠ This project's GitHub account (alt) cannot see"),
            "{c}"
        );
        assert!(c.contains("Could not resolve to a Repository with the name 'org/repo'"));
        assert!(c.contains("give that account access"));
        assert!(c.contains("set the project's GitHub account"), "{c}");
        assert!(!c.contains("KANBAN_GH_USER"), "{c}");
        assert_eq!(
            comment_as(Account::Board(Some("bot")), GRAPHQL),
            comment(Some("bot"), GRAPHQL)
        );
    }
}
