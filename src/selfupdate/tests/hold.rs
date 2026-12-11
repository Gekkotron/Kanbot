//! The hold of a failed update ([`Updater::held`], [`Updater::note_failure`]).

use std::io::Write;

use super::*;

/// `here` for [`Updater::held`], counting its calls.
fn reads(state: &'static str, n: &std::cell::Cell<u32>) -> impl FnOnce() -> Option<String> {
    move || {
        n.set(n.get() + 1);
        Some(state.into())
    }
}

#[test]
fn a_failure_holds_until_the_checkout_changes_or_an_update_starts() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("logs/u.log");
    let fake = FakeCmd::new();
    fake.hold_detached();
    let up = Updater::new(String::new());
    let n = std::cell::Cell::new(0);
    // Nothing failed: the checkout is not even read.
    assert!(!up.held(&log, reads("feature@c1", &n)));
    let pid = up.start(&fake, &test_plan(), &log).unwrap();
    assert!(!up.held(&log, reads("feature@c1", &n)));
    assert_eq!(n.get(), 0);
    // A failed update by hand is remembered with the checkout as the failure left it.
    fake.release(pid, Some(1));
    up.wait();
    assert!(up.held(&log, reads("feature@c1", &n)));
    assert!(up.held(&log, reads("feature@c1", &n)));
    // Unreadable: still held.
    assert!(up.held(&log, || None));
    // Switched to main: may try again.
    assert!(!up.held(&log, reads("main@c2", &n)));
    // A new start forgets the failure; its own failure records the checkout afresh.
    let pid = up.start_auto(&fake, &test_plan(), &log).unwrap();
    fake.release(pid, Some(1));
    up.wait();
    assert!(up.held(&log, reads("main@c2", &n)));
    assert!(!up.held(&log, reads("main@c3", &n)));
    // A finished update holds nothing.
    let pid = up.start(&fake, &test_plan(), &log).unwrap();
    fake.release(pid, Some(0));
    up.wait();
    assert!(!up.held(&log, reads("main@c3", &n)));
}

#[test]
fn the_checkout_is_noted_once_as_the_failure_left_it() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("logs/u.log");
    let fake = FakeCmd::new();
    fake.hold_detached();
    let up = Updater::new(String::new());
    let n = std::cell::Cell::new(0);
    // Nothing failed, or still running: nothing is read.
    up.note_failure(&log, reads("feature@c1", &n));
    let pid = up.start(&fake, &test_plan(), &log).unwrap();
    up.note_failure(&log, reads("feature@c1", &n));
    assert_eq!(n.get(), 0);
    fake.release(pid, Some(1));
    up.wait();
    // Unreadable: tried again at the next note.
    up.note_failure(&log, || None);
    up.note_failure(&log, reads("feature@c1", &n));
    up.note_failure(&log, reads("feature@c1", &n));
    assert_eq!(n.get(), 1);
    // Switched to main after the note: the first `held` already sees the change.
    assert!(!up.held(&log, reads("main@c1", &n)));
    // A network failure notes nothing.
    let pid = up.start_auto(&fake, &test_plan(), &log).unwrap();
    let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
    writeln!(f, "fatal: Could not resolve host: github.com").unwrap();
    fake.release(pid, Some(1));
    up.wait();
    let before = n.get();
    up.note_failure(&log, reads("main@c1", &n));
    assert_eq!(n.get(), before);
}

#[test]
fn a_network_failure_never_holds_and_never_reads_the_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("logs/u.log");
    let fake = FakeCmd::new();
    fake.hold_detached();
    let up = Updater::new(String::new());
    let n = std::cell::Cell::new(0);
    for output in [
        "fatal: unable to access 'https://github.com/o/r/': Could not resolve host: github.com",
        "ssh: connect to host github.com port 22: Operation timed out",
        "warning: spurious network error (3 tries remaining): [28] Timeout was reached",
        "Caused by:\n  [7] Couldn't connect to server (Failed to connect to index.crates.io port 443)",
    ] {
        let pid = up.start_auto(&fake, &test_plan(), &log).unwrap();
        let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        writeln!(f, "{output}").unwrap();
        fake.release(pid, Some(1));
        up.wait();
        assert!(!up.held(&log, reads("main@c1", &n)), "{output}");
    }
    assert_eq!(n.get(), 0);
    // Stopped by a signal: held, whatever the log says.
    let pid = up.start_auto(&fake, &test_plan(), &log).unwrap();
    fake.release(pid, None);
    up.wait();
    assert!(up.held(&log, reads("main@c1", &n)));
}
