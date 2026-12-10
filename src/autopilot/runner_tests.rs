use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

use super::*;
use crate::store::testutil::temp_store;

type Counter = Arc<AtomicUsize>;

fn cfg() -> Arc<AutopilotConfig> {
    Arc::new(AutopilotConfig::for_tests(std::path::Path::new("/data")))
}

fn counting(result: &'static str) -> (Pass, Counter) {
    let n: Counter = Arc::default();
    let seen = n.clone();
    let pass: Pass = Arc::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
        PassResult::classify(result.into())
    });
    (pass, n)
}

struct Rig {
    _dir: tempfile::TempDir,
    store: Store,
    runner: Arc<Runner>,
    syncs: Counter,
    dispatches: Counter,
}

fn rig(sync_every: Duration) -> Rig {
    let (dir, store) = temp_store();
    let (sync_pass, syncs) = counting("synced 0 card(s)");
    let (dispatch_pass, dispatches) = counting("nothing to start");
    let runner = Runner::with_timing(
        store.clone(),
        Hub::new(),
        cfg(),
        sync_pass,
        dispatch_pass,
        sync_every,
        Duration::from_millis(10),
    );
    Rig {
        _dir: dir,
        store,
        runner,
        syncs,
        dispatches,
    }
}

fn set(rig: &Rig, values: &[(&str, i64)]) {
    rig.store
        .write(|tx| store_settings::update_settings(tx, values))
        .unwrap();
}

fn n(c: &Counter) -> usize {
    c.load(Ordering::SeqCst)
}

#[test]
fn off_or_paused_runs_nothing() {
    let r = rig(Duration::ZERO);
    r.runner.tick();
    set(&r, &[("autopilot_enabled", 1), ("automation_paused", 1)]);
    r.runner.tick();
    assert_eq!((n(&r.syncs), n(&r.dispatches)), (0, 0));
}

#[test]
fn a_tick_syncs_then_dispatches_and_waits_for_the_next_sync() {
    let r = rig(Duration::from_secs(3600));
    set(&r, &[("autopilot_enabled", 1)]);
    r.runner.tick();
    assert_eq!(
        (n(&r.syncs), n(&r.dispatches)),
        (1, 1),
        "sync, then the dispatcher after it"
    );
    r.runner.tick();
    assert_eq!((n(&r.syncs), n(&r.dispatches)), (1, 1), "not due yet");
}

#[test]
fn a_wake_runs_the_dispatcher_without_a_sync() {
    let r = rig(Duration::from_secs(3600));
    set(&r, &[("autopilot_enabled", 1)]);
    r.runner.tick();
    r.runner.wake();
    r.runner.tick();
    assert_eq!((n(&r.syncs), n(&r.dispatches)), (1, 2));
    r.runner.tick();
    assert_eq!(n(&r.dispatches), 2, "the wake is consumed");
}

#[test]
fn a_sync_wake_runs_the_sync_now_then_the_dispatcher() {
    let r = rig(Duration::from_secs(3600));
    set(&r, &[("autopilot_enabled", 1)]);
    r.runner.tick();
    r.runner.wake_sync();
    r.runner.tick();
    assert_eq!((n(&r.syncs), n(&r.dispatches)), (2, 2));
    r.runner.tick();
    assert_eq!(n(&r.syncs), 2, "the wake is consumed");
}

#[test]
fn a_sync_wake_during_a_sync_runs_one_more_after_it() {
    let (dir, store) = temp_store();
    let syncs: Counter = Arc::default();
    let slot: Arc<Mutex<Option<Arc<Runner>>>> = Arc::default();
    let (seen, me) = (syncs.clone(), slot.clone());
    // the first sync gets a wake while it runs, as a comment written mid-pass would
    let sync_pass: Pass = Arc::new(move || {
        if seen.fetch_add(1, Ordering::SeqCst) == 0 {
            me.lock().unwrap().as_ref().unwrap().wake_sync();
        }
        PassResult::classify("synced 0 card(s)".into())
    });
    let (dispatch_pass, _) = counting("nothing to start");
    let runner = Runner::with_timing(
        store.clone(),
        Hub::new(),
        cfg(),
        sync_pass,
        dispatch_pass,
        Duration::from_secs(3600),
        Duration::from_millis(10),
    );
    *slot.lock().unwrap() = Some(runner.clone());
    let r = Rig {
        _dir: dir,
        store,
        runner,
        syncs,
        dispatches: Arc::default(),
    };
    set(&r, &[("autopilot_enabled", 1)]);
    r.runner.tick();
    r.runner.tick();
    assert_eq!(n(&r.syncs), 2, "not lost behind the 60 s wait");
    r.runner.tick();
    assert_eq!(n(&r.syncs), 2);
}

#[test]
fn a_sync_wake_while_off_is_forgotten() {
    let r = rig(Duration::from_secs(3600));
    r.runner.wake_sync();
    r.runner.tick();
    set(&r, &[("autopilot_enabled", 1)]);
    r.runner.tick();
    r.runner.tick();
    assert_eq!(n(&r.syncs), 1);
}

#[test]
fn a_wake_while_off_is_forgotten() {
    let r = rig(Duration::from_secs(3600));
    r.runner.wake();
    r.runner.tick();
    set(&r, &[("autopilot_enabled", 1)]);
    r.runner.tick();
    assert_eq!(
        n(&r.dispatches),
        1,
        "only the sync's own run, not a stale wake"
    );
}

#[test]
fn turning_it_back_on_makes_the_sync_due_at_once() {
    let r = rig(Duration::from_secs(3600));
    set(&r, &[("autopilot_enabled", 1)]);
    r.runner.tick();
    set(&r, &[("autopilot_enabled", 0)]);
    r.runner.tick();
    set(&r, &[("autopilot_enabled", 1)]);
    r.runner.tick();
    assert_eq!(n(&r.syncs), 2);
}

#[test]
fn a_dispatcher_run_due_while_one_is_active_runs_once_more_after_it() {
    let (dir, store) = temp_store();
    let (started_tx, started_rx) = mpsc::channel::<()>();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let go_rx = Mutex::new(go_rx);
    let started_tx = Mutex::new(started_tx);
    let runs: Counter = Arc::default();
    let seen = runs.clone();
    let dispatch_pass: Pass = Arc::new(move || {
        let run = seen.fetch_add(1, Ordering::SeqCst);
        if run == 0 {
            started_tx.lock().unwrap().send(()).unwrap();
            go_rx.lock().unwrap().recv().unwrap();
        }
        PassResult::ok(format!("run {run}"))
    });
    let (sync_pass, _) = counting("synced 0 card(s)");
    let runner = Runner::new(store, Hub::new(), cfg(), sync_pass, dispatch_pass);
    let active = {
        let r = runner.clone();
        thread::spawn(move || r.dispatch())
    };
    started_rx.recv().unwrap();
    assert_eq!(runner.status()["dispatch"]["running"], true);
    // due while running: queued, not run
    assert_eq!(runner.dispatch(), None);
    assert_eq!(
        runner.dispatch(),
        None,
        "any number of requests make one more run"
    );
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    go_tx.send(()).unwrap();
    assert_eq!(active.join().unwrap().as_deref(), Some("run 1"));
    assert_eq!(runs.load(Ordering::SeqCst), 2, "exactly one more run");
    assert_eq!(runner.status()["dispatch"]["running"], false);
    assert_eq!(runner.status()["dispatch"]["last_result"], "run 1");
    drop(dir);
}

#[test]
fn run_now_needs_the_autopilot_on_and_not_paused() {
    let r = rig(Duration::from_secs(3600));
    assert_eq!(r.runner.run_now(), Err(RunError::Off));
    set(&r, &[("autopilot_enabled", 1), ("automation_paused", 1)]);
    assert_eq!(r.runner.run_now(), Err(RunError::Paused));
    set(&r, &[("automation_paused", 0)]);
    let out = r.runner.run_now().unwrap();
    assert_eq!(out, "sync: synced 0 card(s); dispatch: nothing to start");
    assert_eq!((n(&r.syncs), n(&r.dispatches)), (1, 1));
    // the clock restarts: the loop does not sync again right away
    r.runner.tick();
    assert_eq!(n(&r.syncs), 1);
}

#[test]
fn run_now_is_busy_while_a_sync_runs() {
    let (dir, store) = temp_store();
    let (started_tx, started_rx) = mpsc::channel::<()>();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let (go_rx, started_tx) = (Mutex::new(go_rx), Mutex::new(started_tx));
    let sync_pass: Pass = Arc::new(move || {
        started_tx.lock().unwrap().send(()).unwrap();
        go_rx.lock().unwrap().recv().unwrap();
        PassResult::ok("synced 1 card(s)")
    });
    let (dispatch_pass, _) = counting("nothing to start");
    let runner = Runner::new(store.clone(), Hub::new(), cfg(), sync_pass, dispatch_pass);
    store
        .write(|tx| store_settings::update_settings(tx, &[("autopilot_enabled", 1)]))
        .unwrap();
    let ticking = {
        let r = runner.clone();
        thread::spawn(move || r.tick())
    };
    started_rx.recv().unwrap();
    assert_eq!(runner.run_now(), Err(RunError::Busy));
    assert_eq!(runner.status()["sync"]["running"], true);
    go_tx.send(()).unwrap();
    ticking.join().unwrap();
    assert_eq!(runner.status()["sync"]["running"], false);
    drop(dir);
}

#[test]
fn status_records_results_and_errors_and_a_good_run_clears_the_error() {
    let (dir, store) = temp_store();
    let results = Arc::new(Mutex::new(vec![
        "synced 1 card(s); 1 failed (first: T-9: gh: token expired)",
        "synced 1 card(s)",
        "skip: board or super.engineering not reachable (x)",
        "skip: nothing to do",
        "error: boom",
    ]));
    let queue = results.clone();
    let sync_pass: Pass = Arc::new(move || {
        let next = queue.lock().unwrap().pop().unwrap_or("synced 0 card(s)");
        PassResult::classify(next.into())
    });
    let (dispatch_pass, _) = counting("nothing to start");
    let hub = Hub::new();
    let mut rx = hub.subscribe();
    let runner = Runner::with_timing(
        store.clone(),
        hub,
        cfg(),
        sync_pass,
        dispatch_pass,
        Duration::ZERO,
        POLL,
    );
    store
        .write(|tx| store_settings::update_settings(tx, &[("autopilot_enabled", 1)]))
        .unwrap();
    runner.tick();
    let s = runner.status();
    assert_eq!(s["enabled"], true);
    assert_eq!(s["paused"], false);
    assert_eq!(s["sync"]["last_error"], "error: boom");
    assert_eq!(s["sync"]["last_result"], "error: boom");
    assert!(s["sync"]["last_at"].as_str().unwrap().ends_with("+00:00"));
    assert_eq!(rx.try_recv().unwrap(), json!({"type": "autopilot"}));
    runner.tick();
    assert_eq!(
        runner.status()["sync"]["last_error"],
        Value::Null,
        "skip: is not an error"
    );
    runner.tick();
    assert!(
        runner.status()["sync"]["last_error"]
            .as_str()
            .unwrap()
            .contains("not reachable")
    );
    runner.tick();
    assert_eq!(runner.status()["sync"]["last_error"], Value::Null);
    runner.tick();
    assert_eq!(
        runner.status()["sync"]["last_error"],
        "synced 1 card(s); 1 failed (first: T-9: gh: token expired)",
        "a card that failed makes the pass an error"
    );
    drop(dir);
}

#[test]
fn a_panicking_pass_is_an_error_and_does_not_wedge_the_runner() {
    let (dir, store) = temp_store();
    let boom = Arc::new(AtomicBool::new(true));
    let flag = boom.clone();
    let dispatch_pass: Pass = Arc::new(move || {
        if flag.swap(false, Ordering::SeqCst) {
            panic!("oops");
        }
        PassResult::ok("fine")
    });
    let (sync_pass, _) = counting("synced 0 card(s)");
    let runner = Runner::new(store, Hub::new(), cfg(), sync_pass, dispatch_pass);
    assert_eq!(
        runner.dispatch().as_deref(),
        Some("error: the pass panicked")
    );
    assert_eq!(
        runner.status()["dispatch"]["last_error"],
        "error: the pass panicked"
    );
    assert_eq!(runner.dispatch().as_deref(), Some("fine"));
    drop(dir);
}

#[tokio::test]
async fn the_loop_runs_passes_wakes_and_stops() {
    let r = rig(Duration::from_secs(3600));
    set(&r, &[("autopilot_enabled", 1)]);
    let handle = tokio::spawn(r.runner.clone().run());
    for _ in 0..200 {
        if n(&r.syncs) >= 1 && n(&r.dispatches) >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        { n(&r.syncs) == 1 && n(&r.dispatches) == 1 },
        "first sync and dispatch"
    );
    r.runner.wake();
    for _ in 0..200 {
        if n(&r.dispatches) >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        { n(&r.dispatches) == 2 && n(&r.syncs) == 1 },
        "wake dispatches"
    );
    r.runner.stop();
    tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .unwrap()
        .unwrap();
}

#[test]
fn a_start_request_needs_the_autopilot_on_and_wakes_the_dispatcher() {
    let r = rig(Duration::from_secs(3600));
    assert_eq!(r.runner.request_start("T-1"), Err(RunError::Off));
    set(&r, &[("autopilot_enabled", 1), ("automation_paused", 1)]);
    assert_eq!(r.runner.request_start("T-1"), Err(RunError::Paused));
    assert!(r.runner.forced.is_empty(), "nothing was asked");
    set(&r, &[("automation_paused", 0)]);
    r.runner.tick();
    assert_eq!(n(&r.dispatches), 1);
    assert_eq!(r.runner.request_start("T-1"), Ok(()));
    assert!(r.runner.forced.contains("T-1"));
    r.runner.tick();
    assert_eq!(n(&r.dispatches), 2, "the request woke the dispatcher");
    assert_eq!(n(&r.syncs), 1, "without a sync");
}
