//! The autopilot: the 60 s sync, worktree cleanup and the dispatcher that replaces the LLM
//! main agent (docs/ARCHITECTURE.md, "Dispatcher"; docs/BEHAVIOR.md, A.1). Everything that
//! touches the outside goes through [`crate::ext::Cmd`], so tests use a fake.

pub mod awake;
pub mod backoff;
pub mod brief;
pub mod caps;
pub mod cleanup;
pub mod cleanup_retry;
pub mod cleanup_run;
pub mod config;
pub mod discover;
pub mod dispatch;
mod dispatch_pace;
mod dispatch_skip;
pub mod forced;
pub mod intake;
pub mod launch;
pub mod model;
pub mod pass_log;
pub mod plan;
mod plan_wait;
pub mod pr;
pub mod pr_lookup;
pub mod provider_hold;
pub mod reconcile;
mod recover;
mod recover_worker;
pub mod refill;
pub mod relay;
pub mod release;
pub mod reopen;
pub mod resume;
pub mod runner;
pub mod start;
pub mod start_end;
pub mod sync;
mod sync_recovery;
mod sync_util;
pub mod wake;
pub mod wake_deliver;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

pub use config::AutopilotConfig;

use crate::ext::Cmd;
use crate::ext::gh::Gh;
use crate::ext::launcher::Launcher;
use crate::ext::se::Se;
use crate::hooks::Hooks;
use crate::live::ws::Hub;
use crate::store::Store;

/// The primary checkouts super.engineering knows (realpath -> its project id) as of the last
/// pass that could read them. `GET /api/projects` reads it for the project `problem`.
#[derive(Debug, Default)]
pub struct SeCache {
    primaries: Mutex<Option<HashMap<String, String>>>,
    /// super.engineering project id -> `blank_worktree_creation`, when it is not `available`.
    blocked: Mutex<HashMap<String, String>>,
}

impl SeCache {
    pub fn set(&self, map: HashMap<String, String>) {
        *self.primaries.lock().unwrap_or_else(|e| e.into_inner()) = Some(map);
    }

    /// `None` until a pass has read super.engineering.
    pub fn get(&self) -> Option<HashMap<String, String>> {
        self.primaries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_blocked(&self, map: HashMap<String, String>) {
        *self.blocked.lock().unwrap_or_else(|e| e.into_inner()) = map;
    }

    /// The `blank_worktree_creation` value that keeps super.engineering project `se_project`
    /// from getting worktrees.
    pub fn blocked(&self, se_project: &str) -> Option<String> {
        self.blocked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(se_project)
            .cloned()
    }
}

/// Everything a pass needs. Cheap to clone.
#[derive(Clone)]
pub struct Ctx {
    pub store: Store,
    /// The one way to run `se`, `gh`, `git` and `osascript`.
    pub cmd: Arc<dyn Cmd>,
    pub cfg: Arc<AutopilotConfig>,
    pub hub: Hub,
    /// Reactions to the agent statuses the sync writes (an automatic review may follow).
    pub hooks: Arc<dyn Hooks>,
    pub att_dir: PathBuf,
    pub se_cache: Arc<SeCache>,
    /// Cards whose start failed recently.
    pub backoff: Arc<backoff::Backoff>,
    /// Worktree cleanups that failed on a transient `se` error.
    pub cleanup_retry: Arc<cleanup_retry::CleanupRetry>,
    /// Cards a person asked to start now, regardless of the caps.
    pub forced: Arc<forced::Forced>,
    /// Worker CLIs super.engineering refused lately: no start on them while the hold lasts.
    pub provider_holds: Arc<provider_hold::ProviderHolds>,
    /// The sleep assertion held while workers run.
    pub awake: Arc<awake::Awake>,
    /// No new worker while the machine is overloaded (shared with the review queue).
    pub load: Arc<crate::load::LoadGate>,
    /// No new worker while the Claude usage is over a limit, and fewer while the forecast
    /// says fewer agents fit before the reset (`crate::usage`; shared with the review queue).
    pub usage: Arc<crate::usage_gates::UsageGates>,
}

impl Ctx {
    /// The app that runs the workers: super.engineering for now (docs/superpowers/specs/
    /// 2026-12-11-orca-launcher-design.md).
    pub fn launcher(&self) -> Box<dyn Launcher + '_> {
        Box::new(Se::new(&*self.cmd, &self.cfg.se_bin))
    }

    /// A `gh` that reads its token once; make one per pass.
    pub fn gh(&self) -> Gh<'_> {
        Gh::new(&*self.cmd, self.cfg.tool_path(), self.cfg.gh_user.clone())
    }

    pub fn publish(&self, msg: Value) {
        self.hub.publish(msg);
    }

    pub fn publish_agent(&self, task_id: &str) {
        self.publish(json!({"type": "agent", "id": task_id}));
    }
}

/// The outcome of a sync or dispatcher pass, as the status line keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassResult {
    pub result: String,
    /// Set when the pass went wrong in a way worth showing.
    pub error: Option<String>,
}

impl PassResult {
    /// A result that is not an error.
    pub fn ok(result: impl Into<String>) -> Self {
        PassResult {
            result: result.into(),
            error: None,
        }
    }

    /// A result whose text says whether it is an error (docs/BEHAVIOR.md, A.1.2): it starts
    /// with `error:`, or with `skip:` and says `not reachable`, or with `open failed` or
    /// `send failed`, or a sync pass reports cards that failed (`; N failed (first: ...)`).
    pub fn classify(result: String) -> Self {
        let bad = result.starts_with("error:")
            || (result.starts_with("skip:") && result.contains("not reachable"))
            || result.starts_with("open failed")
            || result.starts_with("send failed")
            || (result.starts_with("synced ") && result.contains(" failed (first: "));
        PassResult {
            error: bad.then(|| result.clone()),
            result,
        }
    }
}

/// A store error as the text a pass reports.
pub(crate) fn es(e: crate::store::StoreError) -> String {
    e.to_string()
}

/// A path resolved through symlinks; the path as given when it does not exist.
pub fn real_path(p: &str) -> String {
    std::fs::canonicalize(p).map_or_else(|_| p.to_string(), |r| r.to_string_lossy().into_owned())
}

/// A path's last component.
pub fn basename(p: &str) -> String {
    p.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_string()
}

#[cfg(test)]
mod lifecycle;
#[cfg(test)]
#[path = "sync_codex_tests.rs"]
mod sync_codex_tests;
#[cfg(test)]
pub(crate) mod sync_fixture;
#[cfg(test)]
pub(crate) mod testutil;
