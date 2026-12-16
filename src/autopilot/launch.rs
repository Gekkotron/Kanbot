//! The two-step worker start (docs/BEHAVIOR.md, A.1.8, step 4): `se` only lets an external
//! process create a blank worktree, so the worktree is created first and the agent is
//! launched into it second.

use std::path::Path;

use super::Ctx;
use super::discover::ProjectInfo;
use crate::domain::launcher::display;
use crate::domain::provider::Provider;
use crate::ext::launcher::{Created, Launcher};
use crate::ext::se::{
    AGENT_TIMEOUT, is_refusal, is_timeout, is_transient, pick_launched, provider_refusal,
};
use crate::store::settings;
use rusqlite::OptionalExtension;

/// Longest worktree name.
const NAME_MAX: usize = 40;

/// Looks at the workspace list this many times for a new worktree.
const LIST_TRIES: u32 = 3;
#[cfg(not(test))]
const LIST_DELAY: std::time::Duration = std::time::Duration::from_secs(1);
#[cfg(test)]
const LIST_DELAY: std::time::Duration = std::time::Duration::ZERO;

/// Launches (and opens of a reused worktree) tried while `se` fails on a transient error.
pub const LAUNCH_TRIES: u32 = 4;
/// Wait after the first transient failure; each further one doubles it (5, 10, 20 s).
#[cfg(not(test))]
const LAUNCH_DELAY: std::time::Duration = std::time::Duration::from_secs(5);
#[cfg(test)]
const LAUNCH_DELAY: std::time::Duration = std::time::Duration::ZERO;

/// What the dispatcher says when super.engineering refuses the CLI `provider` (off for the
/// workspace, or not installed).
pub(super) fn provider_refused_text(provider: Provider) -> String {
    format!(
        "{} is not enabled in super.engineering: install it and turn it on there, or pick \
         another worker agent in Settings",
        provider.cli_name()
    )
}

/// The dispatcher's error for a refused start of a worker on `provider`. A provider refusal
/// names the CLI (it also holds the starts, see [`super::provider_hold`]); any other refusal
/// is the project's `launcher` (`se`, `orca`) itself refusing.
pub(super) fn refusal_text(launcher: &str, provider: Provider, why: &str) -> String {
    if provider_refusal(why) {
        provider_refused_text(provider)
    } else {
        format!("{} refused to create a worktree: {why}", display(launcher))
    }
}

/// A worker that runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launched {
    pub worktree: String,
    pub target: Option<String>,
    /// `None` when `se` did not say; the caller asks git.
    pub branch: Option<String>,
}

/// Why a start did not complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchError {
    /// No worktree (the create failed, or it cannot be found): the card may be retried.
    Create(String),
    /// `se` refuses or is unavailable: no card can start until that is fixed.
    Refused(String),
    /// The worktree exists but the agent did not start (a transient failure was already
    /// tried again [`LAUNCH_TRIES`] times): a human has to look.
    Launch { worktree: String, error: String },
}

/// `kb-<card>-<slug of the short title>`: lowercase `[a-z0-9-]`, at most [`NAME_MAX`]
/// characters. The card id keeps it unique per card.
pub fn worktree_name(card_id: &str, short_title: &str) -> String {
    let mut slug = String::new();
    for c in short_title.to_lowercase().chars() {
        let c = if c.is_ascii_alphanumeric() { c } else { '-' };
        if c != '-' || !slug.ends_with('-') {
            slug.push(c);
        }
    }
    let id: String = card_id
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let mut name = format!("kb-{id}-{}", slug.trim_matches('-'));
    name.truncate(NAME_MAX);
    name.trim_end_matches('-').to_string()
}

/// Create the worktree, find its path and launch the agent in it, on `model` (`None`: the
/// provider's default).
pub fn launch(
    ctx: &Ctx,
    project: &ProjectInfo,
    names: (&str, &str),
    label: &str,
    provider: Provider,
    model: Option<&str>,
    brief: &Path,
) -> Result<Launched, LaunchError> {
    let app = display(project.launcher);
    let (Some(se_project), Some(workspace)) = (
        project.se_project.as_deref(),
        project.se_workspace.as_deref(),
    ) else {
        return Err(LaunchError::Create(format!(
            "no {app} workspace for this project"
        )));
    };
    let prompt = std::fs::read_to_string(brief)
        .map_err(|e| LaunchError::Create(format!("brief {}: {e}", brief.display())))?;
    let name = worktree_name(names.0, names.1);
    let card_id = names.0;
    let se = ctx.launcher_named(project.launcher);
    let (mut path, target, reused) = match se.create_worktree(workspace, se_project, label, &name) {
        Ok(made) => (made.path, made.target, false),
        // A worktree of that name left by an earlier attempt is reused.
        Err(e) if !is_refusal(&e) => match existing(&*se, se_project, &name) {
            Some(found) => (Some(found), None, true),
            None => return Err(LaunchError::Create(e)),
        },
        Err(e) => return Err(LaunchError::Refused(e)),
    };
    let mut branch = None;
    if path.is_none() {
        for attempt in 0..LIST_TRIES {
            if attempt > 0 {
                std::thread::sleep(LIST_DELAY);
            }
            let list = se
                .inventory(AGENT_TIMEOUT)
                .map_err(refusal_or(LaunchError::Create))?;
            if let Some(found) = list.find_worktree(se_project, &name) {
                path = Some(found.path);
                branch = found.branch;
                break;
            }
        }
    }
    let Some(worktree) = path else {
        return Err(LaunchError::Create(format!(
            "worktree {name} not found in {app} after creating it"
        )));
    };
    // Sync may have closed the worktree of an earlier attempt (its files are kept, but `se`
    // no longer runs it): register it again before an agent is launched in it. `se workspace
    // list` does not say whether it is closed, so it is always opened (harmless when open).
    // A transient failure is tried again like a launch; any other failure is a start failure
    // of a worktree that exists, so the card blocks with it.
    if reused {
        let open = || se.worktree_open(&worktree, Some(label));
        if let Err(error) = with_retries(ctx, card_id, label, "open", open, Err) {
            return Err(LaunchError::Launch { worktree, error });
        }
    }
    let agent = (provider, model);
    match run_agent(ctx, &*se, card_id, &worktree, agent, label, &prompt) {
        Ok(run) => Ok(Launched {
            target: run.target.or(target),
            worktree,
            branch,
        }),
        // The provider is off or not installed: no card can start on it (the worktree stays
        // and is reused by the next try).
        Err(error) if provider_refusal(&error) => Err(LaunchError::Refused(error)),
        Err(error) => Err(LaunchError::Launch { worktree, error }),
    }
}

/// Launch the agent in `worktree`, with the tries of [`with_retries`]. A timeout is never
/// tried again (see [`adopt`]).
fn run_agent(
    ctx: &Ctx,
    se: &dyn Launcher,
    card_id: &str,
    worktree: &str,
    (provider, model): (Provider, Option<&str>),
    label: &str,
    prompt: &str,
) -> Result<Created, String> {
    let launch = || se.launch(worktree, provider, model, label, prompt);
    let timed_out = |e| adopt(se, worktree, label, provider, e);
    with_retries(ctx, card_id, label, "launch", launch, timed_out)
}

/// Run the `se` call `call` (`what`, for the log). A transient `se` failure is tried again,
/// up to [`LAUNCH_TRIES`] times with a doubling wait, unless the card left its claim or the
/// autopilot stopped meanwhile; any other failure ends it. A call Kanbot killed at its
/// timeout may have done its work, so it is never simply run again: `timed_out` decides.
fn with_retries<T>(
    ctx: &Ctx,
    card_id: &str,
    label: &str,
    what: &str,
    mut call: impl FnMut() -> Result<T, String>,
    timed_out: impl FnOnce(String) -> Result<T, String>,
) -> Result<T, String> {
    let (mut attempt, mut delay) = (1, LAUNCH_DELAY);
    loop {
        let e = match call() {
            Ok(answer) => return Ok(answer),
            Err(e) => e,
        };
        if is_timeout(&e) {
            return timed_out(e);
        }
        if !is_transient(&e) {
            return Err(e);
        }
        if attempt >= LAUNCH_TRIES {
            return Err(format!("{e} ({attempt} tries)"));
        }
        tracing::warn!("dispatch: {label}: {what} try {attempt} failed, again: {e}");
        std::thread::sleep(delay);
        if let Some(why) = stop_reason(ctx, card_id) {
            tracing::warn!("dispatch: {label}: {what} not tried again: {why}");
            return Err(format!("{e} (stopped after try {attempt}: {why})"));
        }
        attempt += 1;
        delay *= 2;
    }
}

/// A launch that timed out may have started the agent before `se` was killed: launching
/// again would put a second worker in the same worktree. The one running agent of this card
/// of the worker's provider that `se` lists there is used ([`pick_launched`]): never an
/// exited agent of an earlier attempt in a reused worktree, nor another tab. Without one the
/// launch failed.
fn adopt(
    se: &dyn Launcher,
    worktree: &str,
    label: &str,
    provider: Provider,
    error: String,
) -> Result<Created, String> {
    let agents = se.agents(worktree).map(Option::unwrap_or_default);
    match agents.map(|all| pick_launched(&all, label, provider.as_str())) {
        Ok(Some(agent)) => {
            tracing::warn!("dispatch: {label}: launch timed out but the agent runs; using it");
            Ok(Created {
                path: None,
                target: agent.stable_target_id,
            })
        }
        Ok(None) => Err(format!(
            "{error} (no running agent of this card in the worktree; not tried again)"
        )),
        Err(list) => Err(format!(
            "{error} (its agents cannot be read: {list}; not tried again)"
        )),
    }
}

/// Why the launch tries must stop: the autopilot was turned off or paused, or the card left
/// `analyst` (a person moved it). A read failure does not stop them.
fn stop_reason(ctx: &Ctx, card_id: &str) -> Option<String> {
    match ctx.store.read(settings::current) {
        Ok(s) if !s.autopilot_enabled => return Some("the autopilot was turned off".into()),
        Ok(s) if s.automation_paused => return Some("automation was paused".into()),
        Ok(_) => {}
        Err(e) => tracing::warn!("dispatch: {card_id}: settings unreadable: {e}"),
    }
    let status = ctx.store.read(|c| {
        Ok(
            c.query_row("SELECT status FROM tasks WHERE id=?1", [card_id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?,
        )
    });
    match status {
        Ok(Some(s)) if s == "analyst" => None,
        Ok(Some(s)) => Some(format!("the card moved to {s}")),
        Ok(None) => Some("the card is gone".into()),
        Err(e) => {
            tracing::warn!("dispatch: {card_id}: status unreadable: {e}");
            None
        }
    }
}

/// The path of the worktree `name` of `se_project`, if the launcher already lists it.
fn existing(se: &dyn Launcher, se_project: &str, name: &str) -> Option<String> {
    let list = se.inventory(AGENT_TIMEOUT).ok()?;
    list.find_worktree(se_project, name).map(|f| f.path)
}

/// Turn an `se` error into [`LaunchError::Refused`] when `se` refuses, else `other`.
fn refusal_or(other: fn(String) -> LaunchError) -> impl Fn(String) -> LaunchError {
    move |e| {
        if is_refusal(&e) {
            LaunchError::Refused(e)
        } else {
            other(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_lowercase_slugs_of_at_most_40_characters() {
        assert_eq!(
            worktree_name("T-012", "Fix the Dispatcher: two-step!"),
            "kb-t-012-fix-the-dispatcher-two-step"
        );
        assert_eq!(worktree_name("T-7", "  "), "kb-t-7");
        assert_eq!(
            worktree_name("T-7", "Ünïcode ✓ title"),
            "kb-t-7-n-code-title"
        );
        let long = worktree_name("T-1234", &"word ".repeat(20));
        assert!(long.len() <= 40, "{long}");
        assert!(long.starts_with("kb-t-1234-word-word"));
        assert!(!long.ends_with('-'));
        assert!(
            long.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        );
    }
}
