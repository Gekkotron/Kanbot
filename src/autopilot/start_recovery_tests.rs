//! Recoverable start failures wait on a persistent back-off instead of striking
//! (docs/BEHAVIOR.md, A.1.8, step 4). Passes run at a fake clock: `run_dispatch_at`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};

use super::tests::{creates, enabled, se_list};
use super::*;
use crate::autopilot::backoff::Backoff;
use crate::autopilot::testutil::Fixture;
use crate::domain::time::parse_iso;
use crate::ext::cmd::CmdOutput;
use crate::store::{recovery, task_ops, workers};

type Hook = Arc<Mutex<Option<Box<dyn Fn() + Send>>>>;

const SOCKET: &str = "could not configure socket: Invalid argument (os error 22)";

struct Board {
    f: Fixture,
    card: String,
    /// Whether `se worktree create` works yet.
    up: Arc<AtomicBool>,
    /// Runs when `se worktree create` is called (a person acting meanwhile).
    on_create: Hook,
    /// Whether `se layout run` works.
    launch: Arc<AtomicBool>,
    /// Runs when `se layout run` is called (a person acting meanwhile).
    on_launch: Hook,
    /// What a failing create says: the exit code and the text.
    error: Arc<Mutex<(i32, String)>>,
    /// The fake clock's origin: an hour ago, so a person's move (real time) is after it.
    t0: DateTime<Utc>,
}

fn board() -> Board {
    let f = Fixture::new();
    enabled(&f);
    let repo = f.project("demo", "normal");
    let card = f.card_in("demo", "card", "approved", "normal");
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    let up = Arc::new(AtomicBool::new(false));
    let error = Arc::new(Mutex::new((1, SOCKET.to_string())));
    let on_create: Hook = Arc::default();
    let (flag, wt, err) = (up.clone(), f.dir.path().join("wt-ok"), error.clone());
    let hook = on_create.clone();
    f.fake.on_fn("/fake/bin/se worktree create", move |_| {
        if let Some(act) = hook.lock().unwrap().as_ref() {
            act();
        }
        if flag.load(Ordering::SeqCst) {
            CmdOutput::ok(serde_json::json!({"path": wt}).to_string())
        } else {
            let (code, text) = err.lock().unwrap().clone();
            CmdOutput::fail(code, &text)
        }
    });
    let launch = Arc::new(AtomicBool::new(true));
    let ok = launch.clone();
    let on_launch: Hook = Arc::default();
    let hook = on_launch.clone();
    f.fake.on_fn("/fake/bin/se layout run", move |_| {
        if let Some(act) = hook.lock().unwrap().as_ref() {
            act();
        }
        if ok.load(Ordering::SeqCst) {
            CmdOutput::ok("{}")
        } else {
            CmdOutput::fail(4, SOCKET)
        }
    });
    f.fake.on("git -C", CmdOutput::ok("b"));
    Board {
        f,
        card,
        up,
        on_create,
        launch,
        on_launch,
        error,
        t0: Utc::now() - TimeDelta::hours(1),
    }
}

impl Board {
    fn at(&self, minutes: i64) -> DateTime<Utc> {
        self.t0 + TimeDelta::minutes(minutes)
    }

    fn row(&self) -> Option<recovery::Episode> {
        self.f
            .ctx
            .store
            .read(|c| recovery::get(c, &self.card, recovery::PATH_START))
            .unwrap()
    }

    fn next_at(&self) -> DateTime<Utc> {
        parse_iso(&self.row().unwrap().next_at.unwrap()).unwrap()
    }

    fn texts(&self) -> Vec<String> {
        self.f
            .comments(&self.card)
            .into_iter()
            .map(|(_, t)| t)
            .collect()
    }

    fn count(&self, prefix: &str) -> usize {
        self.texts()
            .iter()
            .filter(|t| t.starts_with(prefix))
            .count()
    }
}

#[test]
fn a_socket_error_never_strikes() {
    let b = board();
    let mut now = b.at(0);
    for pass in 1..=5 {
        run_dispatch_at(&b.f.ctx, now);
        assert_eq!(b.f.status(&b.card), "approved", "pass {pass}");
        assert_eq!(creates(&b.f).len(), pass);
        now = b.next_at() + TimeDelta::seconds(1);
    }
    assert_eq!(b.count("↻ waiting"), 1);
    assert_eq!(b.count("autopilot: could not start a worker"), 0);
    assert!(b.f.ctx.store.read(workers::running).unwrap().is_empty());
    assert!(!b.f.ctx.backoff.skip(&b.card), "no in-memory strike either");
}

#[test]
fn start_wait_survives_a_restart() {
    let mut b = board();
    run_dispatch_at(&b.f.ctx, b.at(0));
    assert_eq!(creates(&b.f).len(), 1);
    b.f.restart();
    run_dispatch_at(&b.f.ctx, b.at(1));
    assert_eq!(creates(&b.f).len(), 1, "still waiting after the restart");
    run_dispatch_at(&b.f.ctx, b.next_at() + TimeDelta::seconds(1));
    assert_eq!(creates(&b.f).len(), 2);
}

#[test]
fn a_permanent_error_still_blocks_on_the_third() {
    let mut b = board();
    b.f.ctx.backoff = Arc::new(Backoff::new(Duration::ZERO));
    *b.error.lock().unwrap() = (3, "worktree has uncommitted changes".into());
    for pass in 1..=2 {
        run_dispatch_at(&b.f.ctx, b.at(pass));
        assert_eq!(b.f.status(&b.card), "approved");
    }
    run_dispatch_at(&b.f.ctx, b.at(3));
    assert_eq!(b.f.status(&b.card), "blocked");
    assert_eq!(
        b.count("autopilot: could not start a worker 3 times in a row"),
        1
    );
    assert!(b.row().is_none(), "no wait for a permanent error");
}

#[test]
fn a_started_card_ends_the_episode() {
    let b = board();
    run_dispatch_at(&b.f.ctx, b.at(0));
    assert!(b.row().is_some());
    b.up.store(true, Ordering::SeqCst);
    run_dispatch_at(&b.f.ctx, b.next_at() + TimeDelta::seconds(1));
    assert_eq!(b.f.status(&b.card), "analyst");
    assert!(b.row().is_none());
}

#[test]
fn a_person_move_ends_the_wait() {
    let b = board();
    run_dispatch_at(&b.f.ctx, b.at(0));
    run_dispatch_at(&b.f.ctx, b.at(1));
    assert_eq!(creates(&b.f).len(), 1);
    b.f.ctx
        .store
        .write(|tx| {
            task_ops::move_to(tx, &b.card, "analyst", "user", None, None, None)?;
            task_ops::move_to(tx, &b.card, "approved", "user", None, None, None)
        })
        .unwrap();
    b.up.store(true, Ordering::SeqCst);
    run_dispatch_at(&b.f.ctx, b.at(1));
    assert_eq!(b.f.status(&b.card), "analyst", "started at once");
    assert!(b.row().is_none());
}

#[test]
fn a_45_minute_se_outage_never_blocks() {
    let b = board();
    let mut tries = Vec::new();
    for minute in 0..=80 {
        if minute >= 45 {
            b.up.store(true, Ordering::SeqCst);
        }
        let before = creates(&b.f).len();
        run_dispatch_at(&b.f.ctx, b.at(minute));
        assert_ne!(b.f.status(&b.card), "blocked", "minute {minute}");
        if creates(&b.f).len() > before {
            tries.push(minute);
        }
    }
    assert_eq!(tries, [0, 5, 15, 35, 75]);
    assert_eq!(b.f.status(&b.card), "analyst");
    assert!(b.row().is_none());
}

#[test]
fn a_card_a_person_moved_gets_no_wait() {
    let b = board();
    let (store, card) = (b.f.ctx.store.clone(), b.card.clone());
    // the person moves the card while `se` is failing, so the abandon conflicts
    *b.on_create.lock().unwrap() = Some(Box::new(move || {
        store
            .write(|tx| task_ops::move_to(tx, &card, "backlog", "user", None, None, None))
            .unwrap();
    }));
    run_dispatch_at(&b.f.ctx, b.at(0));
    assert_eq!(creates(&b.f).len(), 1);
    assert_eq!(b.f.status(&b.card), "backlog");
    assert!(b.row().is_none());
    assert_eq!(b.count("↻ waiting"), 0);
}

#[test]
fn a_half_started_worker_blocks_and_waits() {
    let b = board();
    b.up.store(true, Ordering::SeqCst);
    b.launch.store(false, Ordering::SeqCst);
    run_dispatch_at(&b.f.ctx, b.at(0));
    assert_eq!(b.f.status(&b.card), "blocked");
    assert_eq!(b.count("autopilot: worktree "), 1, "today's block comment");
    assert_eq!(b.count("↻ waiting"), 1);
    let row = b.row().expect("a start row");
    assert!(row.next_at.is_some());
}

#[test]
fn a_forced_start_ignores_the_wait() {
    let b = board();
    run_dispatch_at(&b.f.ctx, b.at(0));
    assert_eq!(creates(&b.f).len(), 1);
    b.f.ctx.forced.add(&b.card);
    run_dispatch_at(&b.f.ctx, b.at(1));
    assert_eq!(creates(&b.f).len(), 2, "tried inside the wait");
    assert_eq!(b.row().unwrap().tries, 1, "and counted as a try");
}

#[test]
fn a_card_that_leaves_its_column_ends_the_wait() {
    let b = board();
    run_dispatch_at(&b.f.ctx, b.at(0));
    assert_eq!(b.count("↻ waiting"), 1);
    b.f.ctx
        .store
        .write(|tx| task_ops::move_to(tx, &b.card, "backlog", "user", None, None, None))
        .unwrap();
    run_dispatch_at(&b.f.ctx, b.at(1));
    assert!(b.row().is_none(), "the card is in the Backlog");
    // Approved again later: a fresh failure is a new episode with the first wait.
    b.f.ctx
        .store
        .write(|tx| task_ops::move_to(tx, &b.card, "approved", "user", None, None, None))
        .unwrap();
    run_dispatch_at(&b.f.ctx, b.at(100));
    assert_eq!(b.count("↻ waiting"), 2);
    assert_eq!(
        b.next_at().timestamp(),
        (b.at(100) + TimeDelta::minutes(5)).timestamp()
    );
    assert_eq!(b.row().unwrap().tries, 0);
}

#[test]
fn a_person_unblocking_a_half_started_card_ends_the_wait() {
    let b = board();
    b.up.store(true, Ordering::SeqCst);
    b.launch.store(false, Ordering::SeqCst);
    run_dispatch_at(&b.f.ctx, b.at(0));
    assert_eq!(b.f.status(&b.card), "blocked");
    assert!(b.row().is_some());
    b.f.ctx
        .store
        .write(|tx| task_ops::move_to(tx, &b.card, "in_progress", "user", None, None, None))
        .unwrap();
    run_dispatch_at(&b.f.ctx, b.at(1));
    assert!(b.row().is_none());
}

#[test]
fn a_card_a_person_moved_before_the_half_started_block_gets_no_wait() {
    let b = board();
    b.up.store(true, Ordering::SeqCst);
    let (store, card) = (b.f.ctx.store.clone(), b.card.clone());
    // the person moves the card while the launch is failing, so the block conflicts
    b.launch.store(false, Ordering::SeqCst);
    *b.on_launch.lock().unwrap() = Some(Box::new(move || {
        let _ = store.write(|tx| task_ops::move_to(tx, &card, "backlog", "user", None, None, None));
    }));
    run_dispatch_at(&b.f.ctx, b.at(0));
    assert_eq!(b.f.status(&b.card), "backlog");
    assert!(b.row().is_none(), "no wait for a card a person moved");
    assert_eq!(b.count("↻ waiting"), 0);
    assert_eq!(
        b.count("autopilot: worktree "),
        1,
        "the reason is a comment"
    );
}
