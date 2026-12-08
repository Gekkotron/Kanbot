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
    let wt = "/work/wt-1".to_string();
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
