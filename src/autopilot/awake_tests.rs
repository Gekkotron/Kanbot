use super::*;
use crate::autopilot::testutil::Fixture;
use crate::domain::worker::WorkerState;
use crate::ext::FakeCmd;

fn log() -> PathBuf {
    PathBuf::from("/nowhere/awake.log")
}

#[test]
fn the_assertion_follows_the_worker_count() {
    let fake = FakeCmd::new();
    fake.hold_detached();
    let awake = Awake::new("macos", 1);
    awake.update(&fake, &log(), 0);
    assert!(fake.calls().is_empty() && awake.held_pid().is_none());
    awake.update(&fake, &log(), 1);
    let pid = awake.held_pid().expect("held");
    assert_eq!(fake.calls(), ["caffeinate -i -w 1"]);
    awake.update(&fake, &log(), 2);
    assert_eq!(fake.calls().len(), 1, "one assertion at a time");
    awake.update(&fake, &log(), 0);
    assert_eq!(fake.calls()[1], format!("kill -TERM {pid}"));
    assert!(awake.held_pid().is_none());
    awake.update(&fake, &log(), 0);
    assert_eq!(fake.calls().len(), 2);
}

#[test]
fn an_assertion_that_died_is_started_again() {
    let fake = FakeCmd::new();
    fake.hold_detached();
    let awake = Awake::new("macos", 1);
    awake.update(&fake, &log(), 1);
    let first = awake.held_pid().unwrap();
    fake.release(first, Some(1));
    awake.update(&fake, &log(), 1);
    let second = awake.held_pid().unwrap();
    assert_ne!(first, second);
    assert_eq!(fake.calls(), ["caffeinate -i -w 1", "caffeinate -i -w 1"]);
    // a dead one is not killed when the count drops
    fake.release(second, None);
    awake.update(&fake, &log(), 0);
    assert_eq!(fake.calls().len(), 2);
}

#[test]
fn a_failed_start_is_retried_and_an_unknown_os_does_nothing() {
    let fake = FakeCmd::new();
    fake.missing("caffeinate");
    let awake = Awake::new("macos", 1);
    awake.update(&fake, &log(), 1);
    awake.update(&fake, &log(), 1);
    assert_eq!(fake.calls().len(), 2, "retried each pass");
    assert!(awake.held_pid().is_none());

    let other = FakeCmd::new();
    Awake::new("freebsd", 1).update(&other, &log(), 3);
    assert!(other.calls().is_empty());
}

#[test]
fn keep_awake_counts_the_running_workers() {
    let f = Fixture::new();
    f.fake.hold_detached();
    f.project("demo", "normal");
    let card = f.card_in("demo", "a card", "in_progress", "normal");
    f.ctx.keep_awake();
    assert!(f.ctx.awake.held_pid().is_none(), "no worker");
    let worker = f.worker(&card, "demo", WorkerState::Running, Some("/work/wt-1"));
    f.ctx.keep_awake();
    let pid = f.ctx.awake.held_pid().expect("one worker runs");
    assert_eq!(f.fake.calls(), ["caffeinate -i -w 1"]);
    f.ctx
        .store
        .write(|tx| {
            tx.execute("UPDATE workers SET state='done' WHERE id=?1", [worker])?;
            Ok(())
        })
        .unwrap();
    f.ctx.keep_awake();
    assert_eq!(f.fake.calls()[1], format!("kill -TERM {pid}"));
    assert!(f.ctx.awake.held_pid().is_none());
}
