//! A throwaway board with a review service whose every external command goes to a fake.

use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::sync::mpsc::Receiver;

use super::queue::{ReviewService, Submitted};
use super::{Mode, REVIEW_KEY, ReviewConfig};
use crate::ext::FakeCmd;
use crate::ext::cmd::CmdOutput;
use crate::ext::load::FakeLoad;
use crate::ext::usage::FakeUsage;
use crate::live::ws::Hub;
use crate::load::LoadGate;
use crate::store::agent_status::{self, NewAgentStatus};
use crate::store::projects::{self, ProjectPatch};
use crate::store::task_ops::{self, NewTask};
use crate::store::testutil::{add_task, temp_store};
use crate::store::{Store, command_ops, jobs, settings as store_settings};
use crate::usage::UsageGate;
use crate::usage_gates::UsageGates;

pub const PR: &str = "https://github.com/bot/r/pull/7";

pub const STARTED: &str = "Mon Dec  8 10:00:00 2026\n";

pub struct Fx {
    pub dir: tempfile::TempDir,
    pub store: Store,
    pub fake: Arc<FakeCmd>,
    pub svc: Arc<ReviewService>,
    pub live: Receiver<Value>,
    pub hub: Hub,
    /// The machine's load as the queue reads it: 0 on 8 CPUs unless a test sets it.
    pub load: Arc<FakeLoad>,
    /// The Claude usage as the queue reads it: unreadable unless a test sets it.
    pub usage_src: Arc<FakeUsage>,
    /// The usage gate over `usage_src`; tests call `refresh` on it.
    pub usage: Arc<UsageGate>,
    /// The Gemini usage as the queue reads it: unreadable unless a test sets it.
    pub gemini_src: Arc<FakeUsage>,
}

impl Fx {
    pub fn new() -> Self {
        let (dir, store) = temp_store();
        let fake = Arc::new(FakeCmd::new());
        fake.hold_detached();
        let hub = Hub::new();
        let live = hub.subscribe();
        let load = Arc::new(FakeLoad::new(Some(0.0), 8));
        let gate = Arc::new(LoadGate::new(load.clone(), Hub::new()));
        let usage_src = Arc::new(FakeUsage::new(Err("usage is not read here".into())));
        let usage = Arc::new(UsageGate::new(usage_src.clone(), Hub::new()));
        let gemini_src = Arc::new(FakeUsage::new(Err("usage is not read here".into())));
        let gates = Arc::new(UsageGates {
            claude: usage.clone(),
            codex: UsageGate::off(),
            gemini: Arc::new(UsageGate::new(gemini_src.clone(), Hub::new())),
        });
        let svc = Self::service_with(&store, &fake, &hub, dir.path(), gate, gates);
        let fx = Fx {
            dir,
            store,
            fake,
            svc,
            live,
            hub,
            load,
            usage_src,
            usage,
            gemini_src,
        };
        fx.set(&[("max_reviewers", 1)]);
        fx
    }

    /// A service on the same board, as after a restart; its load is always 0.
    pub fn service(
        store: &Store,
        fake: &Arc<FakeCmd>,
        hub: &Hub,
        dir: &std::path::Path,
    ) -> Arc<ReviewService> {
        Self::service_with(store, fake, hub, dir, LoadGate::idle(), UsageGates::off())
    }

    fn service_with(
        store: &Store,
        fake: &Arc<FakeCmd>,
        hub: &Hub,
        dir: &std::path::Path,
        load: Arc<LoadGate>,
        usage: Arc<UsageGates>,
    ) -> Arc<ReviewService> {
        let mut cfg = ReviewConfig::for_tests(dir);
        cfg.exe = "/opt/kanbot".into();
        cfg.board_url = "http://board.test".into();
        cfg.lang_fallback = true;
        ReviewService::new(
            store.clone(),
            fake.clone(),
            hub.clone(),
            cfg,
            dir.join("att"),
            load,
            usage,
        )
    }

    pub fn set(&self, v: &[(&str, i64)]) {
        self.store
            .write(|tx| store_settings::update_settings(tx, v))
            .unwrap();
    }

    pub fn card(&self, id: &str) {
        add_task(&self.store, id);
    }

    pub fn submit(&self, id: &str) -> Submitted {
        self.svc
            .submit(id, "default", "a card", Mode::Button)
            .unwrap()
    }

    pub fn jobs(&self) -> Vec<(String, bool, Option<i64>)> {
        self.store
            .read(|c| {
                Ok(jobs::list(c)?
                    .into_iter()
                    .map(|j| (j.task_id, j.running, j.position))
                    .collect())
            })
            .unwrap()
    }

    pub fn runs(&self, id: &str) -> i64 {
        self.store
            .read(|c| command_ops::runs(c, REVIEW_KEY, id))
            .unwrap()
    }

    pub fn spawned(&self) -> Vec<String> {
        self.fake
            .calls()
            .into_iter()
            .filter(|c| c.starts_with("/opt/kanbot"))
            .collect()
    }

    pub fn drain_live(&mut self) -> Vec<Value> {
        let mut out = Vec::new();
        while let Ok(m) = self.live.try_recv() {
            out.push(m);
        }
        out
    }

    /// The card as the board reads it.
    pub fn task(&self, id: &str) -> crate::store::tasks::Task {
        self.store
            .read(|c| crate::store::tasks::get_required(c, &self.svc.att_dir, id, Some(0)))
            .unwrap()
    }

    /// A Testing card with a PR link.
    pub fn pr_card(&self, status: &str) -> String {
        self.store
            .write(|tx| {
                let mut n = NewTask::new("a card", "default");
                n.status = status.into();
                n.links = vec![serde_json::json!({"type": "pr", "value": PR})];
                task_ops::create(tx, &n, "tester")
            })
            .unwrap()
    }

    pub fn auto_merge(&self, on: bool) {
        self.store
            .write(|tx| {
                let p = ProjectPatch {
                    auto_merge: Some(on),
                    ..ProjectPatch::default()
                };
                projects::update(tx, "default", &p).map(|_| ())
            })
            .unwrap();
    }

    /// The worker reports this CI state.
    pub fn agent_ci(&self, id: &str, ci: &str) {
        self.store
            .write(|tx| {
                let s = NewAgentStatus {
                    state: "working".into(),
                    ci: ci.into(),
                    ..NewAgentStatus::default()
                };
                agent_status::set(tx, id, &s, "worker").map(|_| ())
            })
            .unwrap();
    }
}

/// `gh pr view --json headRefOid,mergeable,...` answering head `sha`, mergeable or not, with
/// no base branch name.
pub fn head_json(sha: &str, mergeable: &str) -> CmdOutput {
    CmdOutput::ok(format!(
        r#"{{"headRefOid":"{sha}","mergeable":"{mergeable}"}}"#
    ))
}

/// What GitHub answers the CI sweep (`gh pr checks`, `gh pr view`); a test changes it
/// between sweeps.
#[derive(Clone)]
pub struct Github {
    checks: Arc<Mutex<CmdOutput>>,
    head: Arc<Mutex<CmdOutput>>,
}

impl Github {
    pub fn checks(&self, out: CmdOutput) {
        *self.checks.lock().unwrap() = out;
    }

    pub fn head(&self, out: CmdOutput) {
        *self.head.lock().unwrap() = out;
    }
}

impl Fx {
    /// A Testing card of an Auto-merge project whose PR reads `checks` on GitHub at head
    /// `sha`, which merges cleanly.
    pub fn swept_card(&self, checks: &str, sha: &str) -> (String, Github) {
        let id = self.pr_card("testing");
        self.auto_merge(true);
        let gh = Github {
            checks: Arc::new(Mutex::new(CmdOutput::ok(checks))),
            head: Arc::new(Mutex::new(head_json(sha, "MERGEABLE"))),
        };
        self.fake.on("gh auth token -u bot", CmdOutput::ok("tok\n"));
        let c = gh.checks.clone();
        self.fake
            .on_fn("gh pr checks", move |_| c.lock().unwrap().clone());
        let h = gh.head.clone();
        self.fake
            .on_fn("gh pr view", move |_| h.lock().unwrap().clone());
        (id, gh)
    }
}
