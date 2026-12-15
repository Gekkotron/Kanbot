//! The loops of the autopilot (docs/BEHAVIOR.md, A.1.2 and A.1.8): the sync every 60 s while
//! the autopilot is on and not paused, and the dispatcher after each sync pass and whenever
//! something may let it start a worker. A pass never overlaps itself: a dispatcher run that
//! comes due while one is active runs once more after it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::Notify;

use super::config::SYNC_EVERY;
use super::discover::{blank_problem, project_problem};
use super::forced::Forced;
use super::{AutopilotConfig, Ctx, PassResult, SeCache, dispatch, intake, real_path, sync};
use crate::domain::settings::Settings;
use crate::live::ws::Hub;
use crate::store::Store;
use crate::store::projects::Project;
use crate::store::settings as store_settings;

/// How often the loop looks at the settings and the clock.
pub const POLL: Duration = Duration::from_millis(500);

/// One kind of pass, ready to run on a worker thread.
pub type Pass = Arc<dyn Fn() -> PassResult + Send + Sync>;

/// What runs on the sync's schedule while the autopilot is off (`false`) or paused (`true`):
/// the comment intake, so a person's comment is noted at once (A.1.4).
pub type OffPass = Arc<dyn Fn(bool) + Send + Sync>;

/// Why `POST /api/autopilot/run` did not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunError {
    Off,
    Paused,
    Busy,
}

impl RunError {
    pub fn text(self) -> &'static str {
        match self {
            RunError::Off => "the autopilot is off",
            RunError::Paused => "automation is paused",
            RunError::Busy => "a pass is already running",
        }
    }
}

#[derive(Debug, Clone, Default)]
struct Kind {
    last_at: Option<String>,
    last_result: Option<String>,
    last_error: Option<String>,
    running: bool,
}

impl Kind {
    fn json(&self) -> Value {
        json!({
            "last_at": self.last_at,
            "last_result": self.last_result,
            "last_error": self.last_error,
            "running": self.running,
        })
    }
}

#[derive(Debug, Default)]
struct State {
    sync: Kind,
    dispatch: Kind,
    /// A dispatcher run came due while one was active.
    again: bool,
    /// When the next sync is due; `None`: right away.
    next_sync: Option<Instant>,
    /// When the next off pass is due, while the autopilot is off or paused.
    next_off: Option<Instant>,
}

pub struct Runner {
    store: Store,
    hub: Hub,
    sync_pass: Pass,
    dispatch_pass: Pass,
    off_pass: OffPass,
    state: Mutex<State>,
    wake: Notify,
    wanted: AtomicBool,
    /// A sync was asked for before its time (a person answered a waiting worker).
    sync_wanted: AtomicBool,
    stopped: AtomicBool,
    stop_signal: Notify,
    sync_every: Duration,
    poll: Duration,
    /// What the last dispatcher run learned about super.engineering, for project problems.
    pub se_cache: Arc<SeCache>,
    /// Cards a person asked to start now; the dispatcher's [`Ctx::forced`].
    pub forced: Arc<Forced>,
    pub cfg: Arc<AutopilotConfig>,
}

fn lock(m: &Mutex<State>) -> MutexGuard<'_, State> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Runner {
    pub fn new(
        store: Store,
        hub: Hub,
        cfg: Arc<AutopilotConfig>,
        sync_pass: Pass,
        dispatch_pass: Pass,
    ) -> Arc<Runner> {
        Self::with_timing(store, hub, cfg, sync_pass, dispatch_pass, SYNC_EVERY, POLL)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn with_timing(
        store: Store,
        hub: Hub,
        cfg: Arc<AutopilotConfig>,
        sync_pass: Pass,
        dispatch_pass: Pass,
        sync_every: Duration,
        poll: Duration,
    ) -> Arc<Runner> {
        Self::build(
            store,
            hub,
            cfg,
            sync_pass,
            dispatch_pass,
            sync_every,
            poll,
            Arc::default(),
            Arc::default(),
            Arc::new(|_| {}),
        )
    }

    /// A runner whose sync and dispatcher do nothing, with `off_pass`.
    #[cfg(test)]
    fn with_off_pass(store: Store, sync_every: Duration, off_pass: OffPass) -> Arc<Runner> {
        let idle: Pass = Arc::new(|| PassResult::ok("nothing"));
        let cfg = Arc::new(AutopilotConfig::for_tests(std::path::Path::new("/data")));
        Self::build(
            store,
            Hub::new(),
            cfg,
            idle.clone(),
            idle,
            sync_every,
            POLL,
            Arc::default(),
            Arc::default(),
            off_pass,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        store: Store,
        hub: Hub,
        cfg: Arc<AutopilotConfig>,
        sync_pass: Pass,
        dispatch_pass: Pass,
        sync_every: Duration,
        poll: Duration,
        se_cache: Arc<SeCache>,
        forced: Arc<Forced>,
        off_pass: OffPass,
    ) -> Arc<Runner> {
        Arc::new(Runner {
            store,
            hub,
            sync_pass,
            dispatch_pass,
            off_pass,
            state: Mutex::default(),
            wake: Notify::new(),
            wanted: AtomicBool::new(false),
            sync_wanted: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            stop_signal: Notify::new(),
            sync_every,
            poll,
            se_cache,
            forced,
            cfg,
        })
    }

    /// The real passes over `ctx`.
    pub fn standard(ctx: Ctx) -> Arc<Runner> {
        let (s, d) = (ctx.clone(), ctx.clone());
        // Each pass ends by updating the sleep assertion from the running workers.
        let sync_pass: Pass =
            Arc::new(move || PassResult::classify(s.awake_after(sync::run_sync(&s))));
        let dispatch_pass: Pass = Arc::new(move || d.awake_after(dispatch::run_dispatch(&d)));
        let o = ctx.clone();
        let off_pass: OffPass = Arc::new(move |paused| intake::run_while_off(&o, paused));
        Self::build(
            ctx.store.clone(),
            ctx.hub.clone(),
            ctx.cfg.clone(),
            sync_pass,
            dispatch_pass,
            SYNC_EVERY,
            POLL,
            ctx.se_cache.clone(),
            ctx.forced.clone(),
            off_pass,
        )
    }

    fn settings(&self) -> Settings {
        self.store
            .read(store_settings::current)
            .unwrap_or_else(|e| {
                tracing::warn!("autopilot: settings unreadable: {e}");
                Settings::defaults(None)
            })
    }

    /// The autopilot problem of a project, for `GET /api/projects`: no repo path, repo not
    /// in its launcher (`se`, `orca`; as of the last dispatcher run that read it), or no
    /// GitHub user (neither its own nor `KANBAN_GH_USER`). Excluded projects have none.
    pub fn problem_for(&self, project: &Project) -> Option<String> {
        if self.cfg.excluded(&project.id) {
            return None;
        }
        let path = project.path.as_deref();
        let kind = crate::domain::launcher::known(&project.launcher);
        let known = self.se_cache.get(kind);
        let user = self.cfg.gh_user_for(project.gh_user.as_deref());
        project_problem(path, known.as_ref(), user.as_deref(), kind).or_else(|| {
            let project = known?.get(&real_path(path?))?.clone();
            self.se_cache
                .blocked(kind, &project)
                .and_then(|v| blank_problem(kind, &v))
        })
    }

    /// `GET /api/autopilot/status`.
    pub fn status(&self) -> Value {
        let s = self.settings();
        let st = lock(&self.state);
        json!({
            "enabled": s.autopilot_enabled,
            "paused": s.automation_paused,
            "sync": st.sync.json(),
            "dispatch": st.dispatch.json(),
        })
    }

    /// Something may let the dispatcher start a worker: run it soon.
    pub fn wake(&self) {
        self.wanted.store(true, Ordering::SeqCst);
        self.wake.notify_one();
    }

    /// A person answered a waiting worker: run a sync soon. Asked while a sync runs, one
    /// more runs after it (that pass may have read the card before the answer).
    pub fn wake_sync(&self) {
        self.sync_wanted.store(true, Ordering::SeqCst);
        self.wake.notify_one();
    }

    /// `POST /api/tasks/{id}/start`: start the card on the next dispatcher run, regardless of
    /// the caps. The caller checked the card.
    pub fn request_start(&self, card_id: &str) -> Result<(), RunError> {
        let s = self.settings();
        if !s.autopilot_enabled {
            return Err(RunError::Off);
        }
        if s.automation_paused {
            return Err(RunError::Paused);
        }
        self.forced.add(card_id);
        self.wake();
        Ok(())
    }

    /// Stop [`Runner::run`] at its next look.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.stop_signal.notify_one();
    }

    /// The loop: tick on a worker thread, then wait for a wake-up, the poll interval or
    /// the stop signal.
    pub async fn run(self: Arc<Self>) {
        while !self.stopped.load(Ordering::SeqCst) {
            let me = Arc::clone(&self);
            if let Err(e) = tokio::task::spawn_blocking(move || me.tick()).await {
                tracing::warn!("autopilot loop: {e}");
            }
            tokio::select! {
                _ = self.wake.notified() => {}
                _ = self.stop_signal.notified() => {}
                _ = tokio::time::sleep(self.poll) => {}
            }
        }
    }
}

mod hooks;
mod tick;

pub use hooks::AutopilotHooks;

#[cfg(test)]
#[path = "runner_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "runner_off_tests.rs"]
mod off_tests;
