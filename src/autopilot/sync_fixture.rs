//! Shared setup for the sync and relay tests: a card with a running worker and a fake `se`.

use crate::autopilot::testutil::Fixture;
use crate::domain::worker::WorkerState;
use crate::ext::cmd::CmdOutput;
use crate::store::agent_status;
use crate::store::worker_sync::{self, SyncMemo};

pub(crate) const PR: &str = "https://github.com/o/r/pull/7";

pub(crate) fn agents(state: &str, id: &str) -> CmdOutput {
    CmdOutput::ok(format!(
        r#"{{"response":{{"agents":[{{"state":"{state}","provider_key":"claude","stable_target_id":"{id}"}}]}}}}"#
    ))
}

pub(crate) fn read(text: &str) -> CmdOutput {
    CmdOutput::ok(
        serde_json::json!({"response": {"targets": [{"messages": [{"text": text}]}]}}).to_string(),
    )
}

pub(crate) struct Setup {
    pub f: Fixture,
    pub card: String,
    pub worker: i64,
    pub wt: String,
}

/// An in-progress card with a running worker in a worktree, and a `se` that answers the
/// preflight.
pub(crate) fn setup() -> Setup {
    let f = Fixture::new();
    f.project("demo", "normal");
    let card = f.card_in("demo", "a card", "in_progress", "normal");
    // a real folder: the sync skips the branch PR lookup for a worktree gone from disk
    let wt_dir = f.dir.path().join("wt-1");
    std::fs::create_dir_all(&wt_dir).unwrap();
    let wt = wt_dir.to_string_lossy().into_owned();
    let worker = f.worker(&card, "demo", WorkerState::Running, Some(&wt));
    f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE workers SET target='t:1', branch='feat/x' WHERE id=?1",
                [worker],
            )?;
            Ok(())
        })
        .unwrap();
    Setup {
        f,
        card,
        worker,
        wt,
    }
}

pub(crate) fn memo(s: &Setup) -> Option<SyncMemo> {
    s.f.ctx
        .store
        .read(|c| worker_sync::get(c, &s.card))
        .unwrap()
}

pub(crate) fn status(s: &Setup) -> Option<agent_status::AgentStatus> {
    s.f.ctx
        .store
        .read(|c| agent_status::get(c, &s.card))
        .unwrap()
}

pub(crate) fn agent_rules(s: &Setup, state: &str, text: &str) {
    let wt = &s.wt;
    s.f.fake.on(
        &format!("/fake/bin/se agents list --worktree {wt}"),
        agents(state, "t:1"),
    );
    s.f.fake.on(
        &format!("/fake/bin/se agent read --worktree {wt}"),
        read(text),
    );
    s.f.fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
}

/// What a fake worker answers: its state and its last message.
pub(crate) type LiveWorker = std::sync::Arc<std::sync::Mutex<(String, String)>>;

/// A fake `se` whose worker state and last message the test can change between passes.
pub(crate) fn live_worker(s: &Setup, state: &str, text: &str) -> LiveWorker {
    let now = std::sync::Arc::new(std::sync::Mutex::new((state.to_string(), text.to_string())));
    let wt = &s.wt;
    let seen = now.clone();
    s.f.fake.on_fn(
        &format!("/fake/bin/se agents list --worktree {wt}"),
        move |_| agents(&seen.lock().unwrap().0, "t:1"),
    );
    let seen = now.clone();
    s.f.fake.on_fn(
        &format!("/fake/bin/se agent read --worktree {wt}"),
        move |_| read(&seen.lock().unwrap().1),
    );
    s.f.fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    s.f.fake.on("/fake/bin/se agent send", CmdOutput::ok("{}"));
    s.f.fake.missing("gh");
    now
}

pub(crate) fn sends(s: &Setup) -> Vec<String> {
    s.f.fake
        .calls()
        .into_iter()
        .filter(|c| c.contains("agent send"))
        .collect()
}
