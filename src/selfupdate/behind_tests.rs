use std::path::Path;
use std::time::{Duration, Instant};

use super::*;
use crate::ext::FakeCmd;
use crate::ext::cmd::CmdOutput;

const REPO: &str = "/src/kanbot";

fn repo() -> &'static Path {
    Path::new(REPO)
}

/// A fake git whose `origin/main` is `main` and which counts `behind` commits.
fn git_at(main: &str, behind: &str) -> FakeCmd {
    let fake = FakeCmd::new();
    fake.on("git -C /src/kanbot fetch", CmdOutput::ok(""));
    fake.on(
        "git -C /src/kanbot rev-parse",
        CmdOutput::ok(format!("{main}\n")),
    );
    fake.on(
        "git -C /src/kanbot rev-list",
        CmdOutput::ok(format!("{behind}\n")),
    );
    fake
}

#[test]
fn counts_the_commits_main_has_that_the_build_has_not() {
    let fake = git_at("m1", "30");
    let d = count(&fake, "/bin", repo(), Some("b0"));
    assert_eq!(
        d,
        Drift {
            behind: Some(30),
            main: Some("m1".into()),
            error: None
        }
    );
    assert_eq!(
        fake.calls(),
        [
            "git -C /src/kanbot rev-parse --verify --quiet origin/main^{commit}",
            "git -C /src/kanbot rev-list --count b0..m1",
        ]
    );
}

#[test]
fn a_build_without_its_commit_counts_nothing() {
    let fake = git_at("m1", "3");
    let d = count(&fake, "/bin", repo(), None);
    assert_eq!(d.behind, None);
    assert_eq!(
        d.error.as_deref(),
        Some("this build does not know its commit")
    );
    assert!(fake.calls().is_empty());
}

#[test]
fn an_unknown_commit_is_an_error_not_a_count() {
    let fake = FakeCmd::new();
    fake.on("git -C /src/kanbot rev-parse", CmdOutput::ok("m1\n"));
    fake.on(
        "git -C /src/kanbot rev-list",
        CmdOutput::fail(128, "fatal: bad revision 'b0..m1'"),
    );
    let d = count(&fake, "/bin", repo(), Some("b0"));
    assert_eq!(d.behind, None);
    assert_eq!(d.main.as_deref(), Some("m1"));
    assert_eq!(
        d.error.as_deref(),
        Some("git rev-list failed: fatal: bad revision 'b0..m1'")
    );
}

#[test]
fn no_origin_main_is_an_error() {
    let fake = FakeCmd::new();
    fake.on("git -C /src/kanbot rev-parse", CmdOutput::fail(1, ""));
    let d = count(&fake, "/bin", repo(), Some("b0"));
    assert_eq!(
        d,
        Drift {
            behind: None,
            main: None,
            error: Some("git rev-parse failed: ".into())
        }
    );
}

#[test]
fn fetch_runs_at_most_every_ten_minutes() {
    let fake = git_at("m1", "0");
    let b = Behind::default();
    let t0 = Instant::now();
    assert!(b.checked_at().is_none());
    assert!(b.fetch_if_due(&fake, "/bin", repo(), t0));
    assert!(b.checked_at().is_some());
    assert!(!b.fetch_if_due(&fake, "/bin", repo(), t0 + Duration::from_secs(60)));
    assert!(!b.fetch_if_due(
        &fake,
        "/bin",
        repo(),
        t0 + FETCH_EVERY - Duration::from_secs(1)
    ));
    assert!(b.fetch_if_due(&fake, "/bin", repo(), t0 + FETCH_EVERY));
    let fetches: Vec<_> = fake
        .calls()
        .into_iter()
        .filter(|c| c.contains(" fetch "))
        .collect();
    assert_eq!(
        fetches,
        [
            "git -C /src/kanbot fetch --quiet origin main",
            "git -C /src/kanbot fetch --quiet origin main"
        ]
    );
}

#[test]
fn a_failed_fetch_is_throttled_too_and_reported_with_the_count() {
    let fake = FakeCmd::new();
    fake.on(
        "git -C /src/kanbot fetch",
        CmdOutput::fail(128, "could not resolve host: github.com"),
    );
    fake.on("git -C /src/kanbot rev-parse", CmdOutput::ok("m1\n"));
    fake.on("git -C /src/kanbot rev-list", CmdOutput::ok("4\n"));
    let b = Behind::default();
    let t0 = Instant::now();
    assert!(b.fetch_if_due(&fake, "/bin", repo(), t0));
    assert!(!b.fetch_if_due(&fake, "/bin", repo(), t0 + Duration::from_secs(1)));
    let d = b.drift(&fake, "/bin", repo(), Some("b0"), t0, COUNT_FRESH);
    // The stale origin/main still counts; the failure is said next to it.
    assert_eq!(d.behind, Some(4));
    assert_eq!(
        d.error.as_deref(),
        Some("git fetch failed: could not resolve host: github.com")
    );
}

#[test]
fn the_count_is_reused_while_fresh_and_redone_after_a_fetch() {
    let fake = git_at("m1", "2");
    let b = Behind::default();
    let t0 = Instant::now();
    let counts = |f: &FakeCmd| f.calls().iter().filter(|c| c.contains("rev-list")).count();
    assert_eq!(
        b.drift(&fake, "/bin", repo(), Some("b0"), t0, COUNT_FRESH)
            .behind,
        Some(2)
    );
    b.drift(
        &fake,
        "/bin",
        repo(),
        Some("b0"),
        t0 + Duration::from_secs(5),
        COUNT_FRESH,
    );
    assert_eq!(counts(&fake), 1);
    b.drift(
        &fake,
        "/bin",
        repo(),
        Some("b0"),
        t0 + COUNT_FRESH,
        COUNT_FRESH,
    );
    assert_eq!(counts(&fake), 2);
    b.fetch_if_due(&fake, "/bin", repo(), t0 + COUNT_FRESH);
    b.drift(
        &fake,
        "/bin",
        repo(),
        Some("b0"),
        t0 + COUNT_FRESH,
        COUNT_FRESH,
    );
    assert_eq!(counts(&fake), 3);
}

#[test]
fn a_count_overtaken_by_a_fetch_is_not_kept() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let behind = Arc::new(Behind::default());
    let fake = git_at("m1", "30");
    // While the status route counts, the update tick fetches a newer main.
    let tick = behind.clone();
    let once = AtomicBool::new(false);
    let fake = {
        let outer = FakeCmd::new();
        outer.on(
            "git -C /src/kanbot rev-parse",
            CmdOutput::ok("m1\n".to_string()),
        );
        outer.on_fn("git -C /src/kanbot rev-list", move |_| {
            if !once.swap(true, Ordering::Relaxed) {
                tick.fetch_if_due(&fake, "/bin", repo(), Instant::now());
            }
            CmdOutput::ok("30\n")
        });
        outer
    };
    let t0 = Instant::now();
    let d = behind.drift(&fake, "/bin", repo(), Some("b0"), t0, COUNT_FRESH);
    assert_eq!(d.behind, Some(30));
    // Not reused: the next caller counts again, against the fetched main.
    behind.drift(&fake, "/bin", repo(), Some("b0"), t0, COUNT_FRESH);
    let counts = fake
        .calls()
        .iter()
        .filter(|c| c.contains("rev-list"))
        .count();
    assert_eq!(counts, 2, "{:?}", fake.calls());
    // A count no fetch overtook is reused.
    behind.drift(&fake, "/bin", repo(), Some("b0"), t0, COUNT_FRESH);
    let counts = fake
        .calls()
        .iter()
        .filter(|c| c.contains("rev-list"))
        .count();
    assert_eq!(counts, 2, "{:?}", fake.calls());
}
