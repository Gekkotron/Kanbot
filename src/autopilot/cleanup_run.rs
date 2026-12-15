//! Worktree cleanup after the release (docs/BEHAVIOR.md, A.1.7): find the released workers
//! whose card is final, decide, act, record the result and say so on the card.

use std::collections::HashMap;

use std::path::Path;

use crate::ext::launcher::WorktreeItem;

use super::cleanup::{self, CardPr, FINAL, Outcome};
use super::cleanup_retry::Verdict;
use super::pr::{PrSources, all_pr_urls, known_pr_url};
use super::sync::post_comment;
use super::{Ctx, basename, es};
use crate::ext::gh::Gh;
use crate::ext::git;
use crate::ext::se::{WORKTREE_TIMEOUT, is_transient};
use crate::store::tasks::{self, Task};
use crate::store::workers::Worker;
use crate::store::{projects, worker_ops};

/// Whether the card's PR is merged on GitHub. Unknown counts as not merged: close, never
/// delete.
fn merged_on_github(gh: &Gh, w: &Worker, card: &Task) -> bool {
    let src = PrSources {
        worker_pr: w.pr.as_deref(),
        links: &card.links,
        agent_pr: card.agent.as_ref().and_then(|a| a.pr_url.as_deref()),
    };
    let Some(url) = known_pr_url(&src) else {
        return false;
    };
    match gh.pr_state(&url) {
        Ok(state) => state.is_some_and(|s| s.eq_ignore_ascii_case("MERGED")),
        Err(e) => {
            tracing::warn!("sync: PR state of {url} unavailable: {e}");
            false
        }
    }
}

/// Every PR url the card has: the worker row, its `pr` links, its agent status.
fn card_pr_urls(w: &Worker, card: &Task) -> Vec<String> {
    all_pr_urls(&PrSources {
        worker_pr: w.pr.as_deref(),
        links: &card.links,
        agent_pr: card.agent.as_ref().and_then(|a| a.pr_url.as_deref()),
    })
}

/// `Ok` when the worktree's HEAD is already on the target branch, so every commit it has is on
/// `origin/<target>`. `Err` is why the files are kept. Git runs in the worktree itself.
fn on_target(ctx: &Ctx, worktree: &str, repo: &str) -> Result<(), String> {
    if worktree.is_empty() {
        return Err("no PR and no worktree path to check".into());
    }
    let path = ctx.cfg.tool_path();
    let target = git::target_branch(&*ctx.cmd, &path, Path::new(repo));
    let from = format!("origin/{target}");
    match git::count_between(&*ctx.cmd, &path, Path::new(worktree), &from, "HEAD") {
        Ok(0) => Ok(()),
        Ok(_) => Err("no PR and unmerged commits".into()),
        Err(e) => Err(format!("no PR and git could not check the commits: {e}")),
    }
}

fn short(oid: &str) -> &str {
    oid.get(..8).unwrap_or(oid)
}

/// `Ok` when the worktree's HEAD is the head commit of one of the card's PRs, so everything
/// in it is on GitHub. A card can carry several PR links (an older one first).
fn head_is_pr_head(ctx: &Ctx, gh: &Gh, w: &Worker, card: &Task, wt: &str) -> Result<(), String> {
    let src = PrSources {
        worker_pr: w.pr.as_deref(),
        links: &card.links,
        agent_pr: card.agent.as_ref().and_then(|a| a.pr_url.as_deref()),
    };
    let urls = all_pr_urls(&src);
    if urls.is_empty() {
        return Err("no PR url to compare with".into());
    }
    let head = git::head_commit(&*ctx.cmd, &ctx.cfg.tool_path(), Path::new(wt))?;
    let mut why = String::new();
    for url in &urls {
        match gh.pr_head_oid(url) {
            Ok(Some(oid)) if oid == head => return Ok(()),
            Ok(Some(oid)) if !oid.is_empty() => {
                why = format!("HEAD {} is not the PR head {}", short(&head), short(&oid));
            }
            Ok(_) => why = "the PR has no head commit".into(),
            Err(e) => why = e,
        }
    }
    Err(why)
}

fn comment_for(name: &str, result: &str, reason: &str) -> Option<String> {
    match result {
        "deleted" => Some(format!("worktree {name} deleted")),
        "closed" => Some(format!(
            "worktree {name} closed, files kept on disk: {reason}"
        )),
        "failed" => Some(format!(
            "worktree {name} cleanup failed: {reason}. Clean it up by hand."
        )),
        _ => None,
    }
}

/// Whether a blocked card will be tried again, so its worktree must stay. A read error is
/// returned: the caller keeps the worktree this pass and decides again on a later one.
fn comes_back(ctx: &Ctx, id: &str) -> Result<bool, String> {
    if super::recover_worker::is_recoverable_block(ctx, id).map_err(es)? {
        return Ok(true);
    }
    ctx.store
        .read(|c| super::recover::is_recoverable_start(c, id))
        .map_err(es)
}

/// Orca lists no git counts: for a done card, the worktree's own git gives them (the files
/// `status --porcelain` shows; nothing unpushed when HEAD is the head commit of one of the
/// card's PRs). A count git cannot give stays unknown, so the worktree is closed, not
/// deleted. `None` when the item has its counts, or is not listed.
fn with_git_counts(
    ctx: &Ctx,
    gh: &Gh,
    w: &Worker,
    card: &Task,
    (wt, repo): (&str, &str),
    items: &Result<Vec<WorktreeItem>, String>,
) -> Option<Result<Vec<WorktreeItem>, String>> {
    let list = items.as_ref().ok()?;
    let found = cleanup::find_item(list, repo, wt)?;
    if found.is_primary || (found.uncommitted.is_some() && found.unpushed.is_some()) {
        return None;
    }
    let mut list = list.clone();
    let id = found.id.clone();
    let item = list.iter_mut().find(|i| i.id == id)?;
    let path = item.path.clone();
    if item.uncommitted.is_none() {
        item.uncommitted = git::uncommitted(&*ctx.cmd, &ctx.cfg.tool_path(), Path::new(&path))
            .map_err(|e| tracing::warn!("sync: {}: {path}: {e}", w.task_id))
            .ok();
    }
    if item.unpushed.is_none() && item.uncommitted == Some(0) {
        item.unpushed = match head_is_pr_head(ctx, gh, w, card, &path) {
            Ok(()) => Some(0),
            Err(why) => {
                tracing::info!("sync: {}: {path}: unpushed work unknown: {why}", w.task_id);
                None
            }
        };
    }
    Some(Ok(list))
}

/// Clean up every pending released worktree, each through the launcher of its worker's
/// project, except those of the launchers in `down` (they do not answer this pass). Returns
/// `(card, worktree name, result)` for each result that changed. A `closed` or `failed`
/// result is looked at again after an hour and reported only when it changes. A first
/// attempt that fails on a transient launcher error is tried again quietly, with back-off,
/// before it is reported as `failed`.
pub fn cleanup_released(
    ctx: &Ctx,
    gh: &Gh,
    now: &str,
    down: &[&str],
) -> Result<Vec<(String, String, String)>, String> {
    let pending = ctx
        .store
        .read(|c| worker_ops::pending_cleanup(c, now))
        .map_err(es)?;
    let mut done = Vec::new();
    let mut repos: Option<HashMap<String, String>> = None;
    let mut items: HashMap<&'static str, Result<Vec<WorktreeItem>, String>> = HashMap::new();
    for w in pending {
        if ctx.cleanup_retry.waiting(w.id, now) {
            continue;
        }
        let kind = ctx.launcher_kind(&w.project_id);
        if down.contains(&kind) {
            continue;
        }
        let wt = w.worktree.clone().unwrap_or_default();
        let name = basename(&wt);
        let seen = w.worktree_cleanup.clone();
        let card = match ctx
            .store
            .read(|c| tasks::get(c, &ctx.att_dir, &w.task_id, Some(0)))
        {
            Ok(Some(card)) => card,
            Ok(None) => continue,
            Err(e) => {
                tracing::warn!(
                    "sync: {}: cannot read the card, cleanup later: {e}",
                    w.task_id
                );
                continue;
            }
        };
        // A card blocked on a transient error keeps its worktree: it comes back to it (a
        // worker block returns to its worker, a half-started start block to its retry).
        // An unknown answer (a read error) keeps it too: cleanup is retried on a later pass.
        let keep = card.status == "blocked"
            && comes_back(ctx, &w.task_id).unwrap_or_else(|e| {
                tracing::warn!(
                    "sync: {}: cannot tell whether the card comes back, keeping its worktree: {e}",
                    w.task_id
                );
                true
            });
        if keep {
            continue;
        }
        let not_final = !FINAL.contains(&card.status.as_str())
            || (seen.as_deref() == Some("closed") && card.status != "done");
        if not_final {
            if let Some(s) = &seen {
                // not final: look again in an hour
                ctx.store
                    .write(|tx| worker_ops::record_cleanup(tx, w.id, &wt, Some(s), s, now))
                    .map_err(es)?;
            }
            continue;
        }
        let still = ctx
            .store
            .read(|c| worker_ops::still_pending(c, w.id, &wt, seen.as_deref()))
            .map_err(es)?;
        if !still {
            continue;
        }
        if repos.is_none() {
            match ctx.store.read(|c| projects::list(c, true)) {
                Ok(list) => {
                    repos = Some(
                        list.into_iter()
                            .map(|p| (p.id, p.path.unwrap_or_default()))
                            .collect(),
                    );
                }
                Err(e) => {
                    tracing::warn!("sync: board projects unavailable, cleanup later: {e}");
                    return Ok(done);
                }
            }
        }
        let repo = repos
            .as_ref()
            .and_then(|r| r.get(&card.project_id))
            .map_or("", String::as_str);
        let app = ctx.launcher_named(kind);
        let items = items
            .entry(kind)
            .or_insert_with(|| app.inventory(WORKTREE_TIMEOUT).map(|inv| inv.items));
        // The card's GitHub calls go as its project's account.
        let card_gh = ctx.gh_for(gh, &w.project_id);
        let gh = &card_gh;
        let counted = (card.status == "done")
            .then(|| with_git_counts(ctx, gh, &w, &card, (&wt, repo), items))
            .flatten();
        let items = counted.as_ref().unwrap_or(items);
        let urls = card_pr_urls(&w, &card);
        let outcome = cleanup::evaluate(
            app.name(),
            &wt,
            repo,
            items,
            &card.status,
            seen.as_deref(),
            |item| {
                if urls.is_empty() && !cleanup::has_pr_state(item) {
                    CardPr::NoPr(on_target(ctx, &item.path, repo))
                } else if merged_on_github(gh, &w, &card) {
                    CardPr::Merged
                } else {
                    CardPr::NotMerged
                }
            },
        );
        let (mut result, mut reason) = match outcome {
            Outcome::Result(r, why) => (r, why),
            Outcome::Act {
                action,
                item_id,
                reason,
            } => {
                // A card without a PR is verified by its commits, not by a PR head.
                let no_pr_path = items
                    .as_ref()
                    .ok()
                    .and_then(|l| l.iter().find(|i| i.id == item_id))
                    .filter(|i| urls.is_empty() && !cleanup::has_pr_state(i))
                    .map(|i| i.path.clone());
                cleanup::act(&*app, action, &item_id, reason, || match no_pr_path {
                    Some(path) => on_target(ctx, &path, repo),
                    None => head_is_pr_head(ctx, gh, &w, &card, &wt),
                })
            }
        };
        if seen.as_deref() == Some("closed") && result == "failed" {
            result = "closed";
        }
        if seen.is_none() && result == "failed" && is_transient(&reason) {
            match ctx.cleanup_retry.failed(w.id, now) {
                Verdict::Later(n) => {
                    tracing::warn!(
                        "sync: {}: worktree {name} cleanup failed ({reason}), try {n}, again later",
                        w.task_id
                    );
                    continue;
                }
                Verdict::GiveUp(n) => reason = format!("{reason} (tried {n} times)"),
            }
        } else {
            ctx.cleanup_retry.clear(w.id);
        }
        ctx.store
            .write(|tx| worker_ops::record_cleanup(tx, w.id, &wt, seen.as_deref(), result, now))
            .map_err(es)?;
        if seen.as_deref() == Some(result) {
            continue;
        }
        tracing::info!(
            "sync: {}: worktree {name} {result}{}",
            w.task_id,
            if reason.is_empty() {
                String::new()
            } else {
                format!(": {reason}")
            }
        );
        done.push((w.task_id.clone(), name.clone(), result.to_string()));
        if let Some(text) = comment_for(&name, result, &reason)
            && let Err(e) = post_comment(ctx, &w.task_id, &text)
        {
            tracing::warn!("sync: {}: cleanup comment not posted: {e}", w.task_id);
        }
    }
    Ok(done)
}

#[cfg(test)]
#[path = "cleanup_run_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "cleanup_force_tests.rs"]
mod force_tests;

#[cfg(test)]
#[path = "cleanup_retry_tests.rs"]
mod retry_tests;

#[cfg(test)]
#[path = "cleanup_nopr_tests.rs"]
mod nopr_tests;
