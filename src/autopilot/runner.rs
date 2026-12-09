//! The loops of the autopilot (docs/BEHAVIOR.md, A.1.2 and A.1.8): the sync every 60 s while
//! the autopilot is on and not paused, and the dispatcher after each sync pass and whenever
//! something may let it start a worker. A pass never overlaps itself: a dispatcher run that
//! comes due while one is active runs once more after it.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::Notify;

use super::config::SYNC_EVERY;
use super::discover::{blank_problem, project_problem};
use super::forced::Forced;
use super::{AutopilotConfig, Ctx, PassResult, SeCache, dispatch, real_path, sync};
use crate::domain::settings::Settings;
use crate::domain::time::now_iso;
use crate::hooks::Hooks;
use crate::live::ws::Hub;
use crate::store::Store;
use crate::store::settings as store_settings;

/// How often the loop looks at the settings and the clock.
pub const POLL: Duration = Duration::from_millis(500);

/// One kind of pass, ready to run on a worker thread.
pub type Pass = Arc<dyn Fn() -> PassResult + Send + Sync>;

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
}

pub struct Runner {
    store: Store,
    hub: Hub,
    sync_pass: Pass,
    dispatch_pass: Pass,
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

/// Run a pass, turning a panic into an error result so the loop keeps going.
fn guarded(pass: &Pass) -> PassResult {
    catch_unwind(AssertUnwindSafe(|| pass()))
        .unwrap_or_else(|_| PassResult::classify("error: the pass panicked".into()))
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
    ) -> Arc<Runner> {
        Arc::new(Runner {
            store,
            hub,
            sync_pass,
            dispatch_pass,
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
    /// in super.engineering (as of the last dispatcher run), or no GitHub user. Excluded
    /// projects have none.
    pub fn problem_for(&self, project_id: &str, path: Option<&str>) -> Option<String> {
        if self.cfg.excluded(project_id) {
            return None;
        }
        let known = self.se_cache.get();
        project_problem(path, known.as_ref(), self.cfg.gh_user.as_deref()).or_else(|| {
            let se_project = known?.get(&real_path(path?))?.clone();
            self.se_cache
                .blocked(&se_project)
                .and_then(|v| blank_problem(&v))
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

    fn record(&self, dispatch: bool, r: &PassResult) {
        {
            let mut st = lock(&self.state);
            let kind = if dispatch {
                &mut st.dispatch
            } else {
                &mut st.sync
            };
            kind.last_at = Some(now_iso());
            kind.last_result = Some(r.result.clone());
            kind.last_error = r.error.clone();
        }
        if let Some(e) = &r.error {
            tracing::warn!(
                "autopilot {}: {e}",
                if dispatch { "dispatch" } else { "sync" }
            );
        } else {
            tracing::info!(
                "autopilot {}: {}",
                if dispatch { "dispatch" } else { "sync" },
                r.result
            );
        }
        self.hub.publish(json!({"type": "autopilot"}));
    }

    /// One sync pass unless one is running.
    fn sync_once(&self) -> Option<String> {
        {
            let mut st = lock(&self.state);
            if st.sync.running {
                return None;
            }
            st.sync.running = true;
        }
        let r = guarded(&self.sync_pass);
        self.record(false, &r);
        lock(&self.state).sync.running = false;
        Some(r.result)
    }

    /// A dispatcher run, now. When one is already active this only asks it to run once more
    /// after it finishes and returns `None`; otherwise it returns the result of the last
    /// run it made.
    pub fn dispatch(&self) -> Option<String> {
        {
            let mut st = lock(&self.state);
            if st.dispatch.running {
                st.again = true;
                return None;
            }
            st.dispatch.running = true;
        }
        loop {
            let r = guarded(&self.dispatch_pass);
            self.record(true, &r);
            let mut st = lock(&self.state);
            if st.again {
                st.again = false;
                continue;
            }
            st.dispatch.running = false;
            return Some(r.result);
        }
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

    /// `POST /api/autopilot/run`: one sync pass and one dispatcher run.
    pub fn run_now(&self) -> Result<String, RunError> {
        let s = self.settings();
        if !s.autopilot_enabled {
            return Err(RunError::Off);
        }
        if s.automation_paused {
            return Err(RunError::Paused);
        }
        {
            let st = lock(&self.state);
            if st.sync.running || st.dispatch.running {
                return Err(RunError::Busy);
            }
        }
        let synced = self.sync_once().ok_or(RunError::Busy)?;
        lock(&self.state).next_sync = Some(Instant::now() + self.sync_every);
        let dispatched = self
            .dispatch()
            .unwrap_or_else(|| "queued behind the running pass".into());
        Ok(format!("sync: {synced}; dispatch: {dispatched}"))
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

    /// One look at the settings and the clock: run what is due.
    pub fn tick(&self) {
        let s = self.settings();
        if !s.autopilot_enabled || s.automation_paused {
            lock(&self.state).next_sync = None;
            self.wanted.store(false, Ordering::SeqCst);
            self.sync_wanted.store(false, Ordering::SeqCst);
            return;
        }
        let due = lock(&self.state)
            .next_sync
            .is_none_or(|at| Instant::now() >= at);
        let mut synced = false;
        if self.sync_wanted.swap(false, Ordering::SeqCst) || due {
            synced = self.sync_once().is_some();
            lock(&self.state).next_sync = Some(Instant::now() + self.sync_every);
        }
        if self.wanted.swap(false, Ordering::SeqCst) || synced {
            self.dispatch();
        }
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

/// The hooks this phase makes live: a card became Approved, a setting changed or the
/// autopilot was turned on, so the dispatcher runs soon; a person answered a waiting worker,
/// so the sync runs soon.
pub struct AutopilotHooks {
    runner: Arc<Runner>,
}

impl AutopilotHooks {
    pub fn new(runner: Arc<Runner>) -> Self {
        AutopilotHooks { runner }
    }
}

impl Hooks for AutopilotHooks {
    fn wake_dispatcher(&self) {
        self.runner.wake();
    }

    fn wake_sync(&self) {
        self.runner.wake_sync();
    }
}

#[cfg(test)]
#[path = "runner_tests.rs"]
mod tests;
