//! The off pass (T-589, docs/BEHAVIOR.md, A.1.4): while the autopilot is off or
//! paused, the comment intake still runs on the sync's schedule, and at once when a person
//! comments.

use std::sync::Mutex;
use std::time::Duration;

use super::*;
use crate::store::testutil::temp_store;

type Seen = Arc<Mutex<Vec<bool>>>;

fn rig(sync_every: Duration) -> (tempfile::TempDir, Store, Arc<Runner>, Seen) {
    let (dir, store) = temp_store();
    let seen: Seen = Arc::default();
    let log = seen.clone();
    let off: OffPass = Arc::new(move |paused| log.lock().unwrap().push(paused));
    let runner = Runner::with_off_pass(store.clone(), sync_every, off);
    (dir, store, runner, seen)
}

fn set(store: &Store, values: &[(&str, i64)]) {
    store
        .write(|tx| store_settings::update_settings(tx, values))
        .unwrap();
}

#[test]
fn off_runs_the_off_pass_on_the_sync_schedule() {
    let (_dir, _store, r, seen) = rig(Duration::from_secs(3600));
    r.tick();
    r.tick();
    assert_eq!(*seen.lock().unwrap(), [false], "once per sync interval");
    r.wake_sync();
    r.tick();
    assert_eq!(
        *seen.lock().unwrap(),
        [false, false],
        "a comment runs it at once"
    );
}

#[test]
fn paused_says_so_and_on_runs_no_off_pass() {
    let (_dir, store, r, seen) = rig(Duration::ZERO);
    set(
        &store,
        &[("autopilot_enabled", 1), ("automation_paused", 1)],
    );
    r.tick();
    assert_eq!(*seen.lock().unwrap(), [true]);
    set(&store, &[("automation_paused", 0)]);
    r.tick();
    r.tick();
    assert_eq!(
        *seen.lock().unwrap(),
        [true],
        "on: the sync does the intake"
    );
}
