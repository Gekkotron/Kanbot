//! A throwaway board for API tests: a temp database and the real router, called with
//! `oneshot`.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;

use std::sync::Arc;

use super::{ApiConfig, AppState, router};
use crate::autopilot::runner::{AutopilotHooks, Runner};
use crate::autopilot::{AutopilotConfig, Ctx, SeCache};
use crate::ext::FakeCmd;
use crate::ext::load::FakeLoad;
use crate::ext::usage::FakeUsage;
use crate::hooks::NoHooks;
use crate::load::LoadGate;
use crate::review::ReviewConfig;
use crate::review::hooks::ReviewHooks;
use crate::review::queue::ReviewService;
use crate::store::task_ops::{self, NewTask};
use crate::store::{DefaultProject, OpenMode, Store};
use crate::usage::UsageGate;
use crate::usage_gates::UsageGates;

pub struct Harness {
    pub _dir: TempDir,
    pub state: AppState,
    /// The machine's load as the board reads it: 0 on 8 CPUs unless a test sets it.
    pub load: Arc<FakeLoad>,
    /// The Claude usage as the board reads it: unreadable unless a test sets it.
    pub usage: Arc<FakeUsage>,
}

impl Harness {
    pub fn new() -> Self {
        Self::with(|_| {})
    }

    pub fn with(tweak: impl FnOnce(&mut ApiConfig)) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Store::open_with(
            &dir.path().join("tasks.db"),
            OpenMode::Create,
            &DefaultProject::default(),
        )
        .expect("open store");
        let mut cfg = ApiConfig::for_tests(dir.path());
        tweak(&mut cfg);
        let load = Arc::new(FakeLoad::new(Some(0.0), 8));
        let state = AppState::new(store, cfg);
        let gate = LoadGate::new(load.clone(), state.hub.clone());
        let usage = Arc::new(FakeUsage::new(Err("usage is not read here".into())));
        let usage_gate = UsageGate::new(usage.clone(), state.hub.clone());
        Harness {
            state: state
                .with_load(Arc::new(gate))
                .with_usage(UsageGates::claude_only(Arc::new(usage_gate))),
            _dir: dir,
            load,
            usage,
        }
    }

    /// Start an autopilot runner on this board whose every external command goes to the
    /// returned fake. Nothing runs by itself: tests call the routes.
    pub fn with_autopilot(
        mut self,
        tweak: impl FnOnce(&mut AutopilotConfig),
    ) -> (Self, Arc<FakeCmd>) {
        let mut cfg = AutopilotConfig::for_tests(self._dir.path());
        tweak(&mut cfg);
        let fake = Arc::new(FakeCmd::new());
        let ctx = Ctx {
            store: self.state.store.clone(),
            cmd: fake.clone(),
            cfg: Arc::new(cfg),
            hub: self.state.hub.clone(),
            hooks: Arc::new(NoHooks),
            att_dir: self.state.cfg.attachments_dir.clone(),
            se_cache: Arc::new(SeCache::default()),
            backoff: Arc::default(),
            cleanup_retry: Arc::default(),
            forced: Arc::default(),
            provider_holds: Arc::default(),
            // Never a real assertion: the cmd is a fake, and the os is pinned.
            awake: Arc::new(crate::autopilot::awake::Awake::new("macos", 1)),
            load: self.state.load.clone(),
            usage: self.state.usage.clone(),
        };
        let runner = Runner::standard(ctx);
        self.state = self
            .state
            .clone()
            .with_hooks(Arc::new(AutopilotHooks::new(runner.clone())))
            .with_autopilot(runner);
        (self, fake)
    }

    /// Start a review queue on this board whose every external command goes to the returned
    /// fake; started reviews stay running until the test releases them. The board's hooks
    /// become the review's.
    pub fn with_review(mut self, tweak: impl FnOnce(&mut ReviewConfig)) -> (Self, Arc<FakeCmd>) {
        let mut cfg = ReviewConfig::for_tests(self._dir.path());
        cfg.exe = "/opt/kanbot".into();
        tweak(&mut cfg);
        let fake = Arc::new(FakeCmd::new());
        fake.hold_detached();
        let svc = ReviewService::new(
            self.state.store.clone(),
            fake.clone(),
            self.state.hub.clone(),
            cfg,
            self.state.cfg.attachments_dir.clone(),
            self.state.load.clone(),
            self.state.usage.clone(),
        );
        self.state = self
            .state
            .clone()
            .with_hooks(Arc::new(ReviewHooks::new(svc.clone())))
            .with_review(svc);
        (self, fake)
    }

    pub fn app(&self) -> Router {
        router(self.state.clone())
    }

    /// Send a raw request and return the response.
    pub async fn send(
        &self,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> Response<Body> {
        let mut req = Request::builder().method(method).uri(uri);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let req = req.body(Body::from(body)).expect("request");
        self.app().oneshot(req).await.expect("response")
    }

    /// Send JSON (or nothing) and parse the answer: JSON when it is JSON, else text.
    pub async fn req_with(
        &self,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut all = headers.to_vec();
        let bytes = match &body {
            Some(v) => {
                all.push(("content-type", "application/json"));
                v.to_string().into_bytes()
            }
            None => Vec::new(),
        };
        let res = self.send(method, uri, &all, bytes).await;
        let status = res.status();
        (status, parse(res).await)
    }

    pub async fn req(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.req_with(method, uri, &[], body).await
    }

    pub async fn get(&self, uri: &str) -> (StatusCode, Value) {
        self.req("GET", uri, None).await
    }

    pub async fn post(&self, uri: &str, body: Value) -> (StatusCode, Value) {
        self.req("POST", uri, Some(body)).await
    }

    /// Create a card straight in the store.
    pub fn card(&self, title: &str, status: &str) -> String {
        self.state
            .store
            .write(|tx| {
                let mut n = NewTask::new(title, "default");
                n.status = status.into();
                task_ops::create(tx, &n, "tester")
            })
            .expect("create card")
    }
}

pub async fn parse(res: Response<Body>) -> Value {
    let bytes = res.into_body().collect().await.expect("body").to_bytes();
    if bytes.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
}

/// The keys of a JSON object, in order.
pub fn keys(v: &Value) -> Vec<&str> {
    v.as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect()
}

pub const PNG: &[u8] = b"\x89PNG\r\n\x1a\n0000";
