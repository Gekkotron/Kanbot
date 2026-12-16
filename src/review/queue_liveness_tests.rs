//! A review re-attached after a restart is followed by `ps` (docs/BEHAVIOR.md, A.2.2,
//! T-750): a `ps` that cannot tell keeps its job row until the run is past the runner's
//! deadline and grace, so a load spike never passes a live runner for dead.

use std::sync::Arc;

use super::*;
use crate::ext::FakeCmd;
use crate::ext::cmd::CmdOutput;
use crate::review::fixture::{Fx, STARTED};

fn restarted(fx: &Fx) -> (Arc<FakeCmd>, Arc<ReviewService>) {
    let fake = Arc::new(FakeCmd::new());
    fake.hold_detached();
    let svc = Fx::service(&fx.store, &fake, &fx.hub, fx.dir.path());
    (fake, svc)
}

/// Backdate the start of `id`'s running job, as if it ran for `secs` seconds.
fn ran_for(fx: &Fx, id: &str, secs: i64) {
    let at = crate::domain::time::format_iso(chrono::Utc::now() - chrono::Duration::seconds(secs));
    fx.store
        .write(|tx| {
            tx.execute(
                "UPDATE command_jobs SET started_at=?1 WHERE task_id=?2",
                rusqlite::params![at, id],
            )?;
            Ok(())
        })
        .unwrap();
}

#[test]
fn a_ps_that_cannot_tell_keeps_the_job_until_past_the_runner_deadline() {
    let fx = Fx::new();
    fx.card("T-1");
    fx.fake.on("ps -o lstart= -p 4000", CmdOutput::ok(STARTED));
    fx.submit("T-1");
    let (fake, svc) = restarted(&fx);
    // Under load `ps` cannot fork (the fake has no answer), then times out.
    fake.missing_once("ps -o lstart= -p 4000");
    svc.restore();
    assert_eq!(fx.jobs(), [("T-1".into(), true, None)], "restore keeps it");
    let timed_out = CmdOutput {
        timed_out: true,
        ..CmdOutput::default()
    };
    fake.on("ps -o lstart= -p 4000", timed_out);
    // Two hours of CI waits and fix calls later, `ps` still cannot tell: kept.
    ran_for(&fx, "T-1", 7200 + 3000);
    svc.tick();
    assert_eq!(fx.jobs(), [("T-1".into(), true, None)], "the tick keeps it");
    // Past the runner's deadline and its grace, no runner can still be working.
    ran_for(&fx, "T-1", 7200 + 3600 + 60);
    svc.tick();
    assert!(fx.jobs().is_empty());
}

#[test]
fn a_missing_start_time_is_followed_while_its_pid_runs() {
    let fx = Fx::new();
    fx.card("T-1");
    fx.submit("T-1"); // no ps answer at spawn: no start time recorded
    let (fake, svc) = restarted(&fx);
    fake.once("ps -o lstart= -p 4000", CmdOutput::ok(STARTED));
    fake.once("ps -o lstart= -p 4000", CmdOutput::ok(STARTED));
    fake.on("ps -o lstart= -p 4000", CmdOutput::fail(1, ""));
    svc.restore();
    svc.tick();
    assert_eq!(fx.jobs(), [("T-1".into(), true, None)]);
    svc.tick();
    assert!(fx.jobs().is_empty(), "no such pid: the job is finished");
}
