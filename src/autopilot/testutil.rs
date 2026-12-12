//! A throwaway board with a fake `Cmd` for autopilot tests. Nothing here can start a real
//! `se`, `gh` or `git`: the only way out of the process is the [`FakeCmd`].

use std::sync::{Arc, Mutex};

use tempfile::TempDir;

use super::{AutopilotConfig, Ctx, SeCache};
use crate::domain::worker::WorkerState;
use crate::ext::FakeCmd;
use crate::ext::load::FakeLoad;
use crate::ext::usage::FakeUsage;
use crate::hooks::Hooks;
use crate::live::ws::Hub;
use crate::load::LoadGate;
use crate::store::projects::{self, NewProject, ProjectPatch};
use crate::store::task_ops::{self, NewTask};
use crate::store::workers::{self, NewWorker};
use crate::store::{DefaultProject, OpenMode, Store};
use crate::usage::UsageGate;
use crate::usage_gates::UsageGates;

/// Counts the hook calls the autopilot makes.
#[derive(Default)]
pub struct RecordingHooks {
    pub reviews: Mutex<Vec<String>>,
}

impl Hooks for RecordingHooks {
    fn maybe_auto_review(&self, task_id: &str) -> bool {
        self.reviews.lock().unwrap().push(task_id.into());
        false
    }
}

pub struct Fixture {
    pub dir: TempDir,
    pub ctx: Ctx,
    pub fake: Arc<FakeCmd>,
    pub hooks: Arc<RecordingHooks>,
    /// The machine's load as the gate reads it: 0 on 8 CPUs unless a test sets it.
    pub load: Arc<FakeLoad>,
    /// The Claude usage as the gate reads it: unreadable unless a test sets it.
    pub usage: Arc<FakeUsage>,
    /// The Codex usage as its gate reads it: unreadable unless a test sets it.
    pub codex_usage: Arc<FakeUsage>,
}

impl Fixture {
    pub fn new() -> Self {
        Self::with(|_| {})
    }

    pub fn with(tweak: impl FnOnce(&mut AutopilotConfig)) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Store::open_with(
            &dir.path().join("tasks.db"),
            OpenMode::Create,
            &DefaultProject::default(),
        )
        .expect("open store");
        let mut cfg = AutopilotConfig::for_tests(dir.path());
        tweak(&mut cfg);
        let fake = Arc::new(FakeCmd::new());
        let hooks = Arc::new(RecordingHooks::default());
        let load = Arc::new(FakeLoad::new(Some(0.0), 8));
        let usage = Arc::new(FakeUsage::new(Err("usage is not read here".into())));
        let codex_usage = Arc::new(FakeUsage::new(Err("usage is not read here".into())));
        let ctx = Self::ctx(
            store,
            &fake,
            &hooks,
            &load,
            [&usage, &codex_usage],
            Arc::new(cfg),
            &dir,
        );
        Fixture {
            dir,
            ctx,
            fake,
            hooks,
            load,
            usage,
            codex_usage,
        }
    }

    fn ctx(
        store: Store,
        fake: &Arc<FakeCmd>,
        hooks: &Arc<RecordingHooks>,
        load: &Arc<FakeLoad>,
        usage: [&Arc<FakeUsage>; 2],
        cfg: Arc<AutopilotConfig>,
        dir: &TempDir,
    ) -> Ctx {
        let hub = Hub::new();
        Ctx {
            store,
            cmd: fake.clone(),
            cfg,
            hub: hub.clone(),
            hooks: hooks.clone(),
            att_dir: dir.path().join("attachments"),
            se_cache: Arc::new(SeCache::default()),
            backoff: Arc::default(),
            cleanup_retry: Arc::default(),
            forced: Arc::default(),
            provider_holds: Arc::default(),
            // Never a real assertion: the cmd is a fake, and the os is pinned.
            awake: Arc::new(crate::autopilot::awake::Awake::new("macos", 1)),
            load: Arc::new(LoadGate::new(load.clone(), hub.clone())),
            usage: Arc::new(UsageGates {
                claude: Arc::new(UsageGate::new(usage[0].clone(), hub.clone())),
                codex: Arc::new(UsageGate::new(usage[1].clone(), hub)),
                gemini: UsageGate::off(),
            }),
        }
    }

    /// The server restarts: a new store and a new context on the same database file, with
    /// nothing kept in memory (back-off, forced starts, super.engineering cache). The fake
    /// and the hooks stay: they stand for the world outside the server.
    pub fn restart(&mut self) {
        let store = Store::open_with(
            &self.dir.path().join("tasks.db"),
            OpenMode::Existing,
            &DefaultProject::default(),
        )
        .expect("reopen store");
        let cfg = self.ctx.cfg.clone();
        self.ctx = Self::ctx(
            store,
            &self.fake,
            &self.hooks,
            &self.load,
            [&self.usage, &self.codex_usage],
            cfg,
            &self.dir,
        );
    }

    /// A card in project `default`.
    pub fn card(&self, title: &str, status: &str) -> String {
        self.card_in("default", title, status, "normal")
    }

    pub fn card_in(&self, project: &str, title: &str, status: &str, priority: &str) -> String {
        self.ctx
            .store
            .write(|tx| {
                let mut n = NewTask::new(title, project);
                n.status = status.into();
                n.priority = priority.into();
                task_ops::create(tx, &n, "tester")
            })
            .expect("create card")
    }

    /// A project with a repo directory that exists (under the temp dir).
    pub fn project(&self, id: &str, priority: &str) -> String {
        let repo = self.dir.path().join(format!("repo-{id}"));
        std::fs::create_dir_all(&repo).expect("repo dir");
        let path = repo.to_string_lossy().into_owned();
        let p = path.clone();
        self.ctx
            .store
            .write(|tx| {
                let mut n = NewProject::new(id, id);
                n.path = Some(p);
                projects::create(tx, &n)?;
                projects::update(
                    tx,
                    id,
                    &ProjectPatch {
                        priority: Some(priority.into()),
                        ..Default::default()
                    },
                )?;
                Ok(())
            })
            .expect("create project");
        path
    }

    pub fn status(&self, task: &str) -> String {
        self.ctx
            .store
            .read(
                |c| Ok(c.query_row("SELECT status FROM tasks WHERE id=?1", [task], |r| r.get(0))?),
            )
            .expect("status")
    }

    /// Comments of a card as `(actor, text)`.
    pub fn comments(&self, task: &str) -> Vec<(String, String)> {
        self.ctx
            .store
            .read(|c| {
                let mut st = c.prepare(
                    "SELECT actor, comment FROM task_history WHERE task_id=?1 \
                     AND comment IS NOT NULL ORDER BY id",
                )?;
                let rows = st.query_map([task], |r| Ok((r.get(0)?, r.get(1)?)))?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            })
            .expect("comments")
    }

    pub fn worker(
        &self,
        task: &str,
        project: &str,
        state: WorkerState,
        worktree: Option<&str>,
    ) -> i64 {
        let mut w = NewWorker::claim(task, project, "2026-12-01T00:00:00+00:00");
        w.state = state;
        w.worktree = worktree.map(String::from);
        self.ctx
            .store
            .write(|tx| workers::insert(tx, &w))
            .expect("worker")
    }

    pub fn worker_row(&self, id: i64) -> workers::Worker {
        self.ctx
            .store
            .read(|c| crate::store::worker_ops::get(c, id))
            .expect("read worker")
            .expect("worker row")
    }

    pub fn settings(&self, values: &[(&str, i64)]) {
        self.ctx
            .store
            .write(|tx| crate::store::settings::update_settings(tx, values))
            .expect("settings");
    }
}
