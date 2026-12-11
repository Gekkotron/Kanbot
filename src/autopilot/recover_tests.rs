//! Start blocks on a transient error go back to Approved (docs/BEHAVIOR.md, A.1.8).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, TimeDelta, Utc};

use super::*;
use crate::autopilot::dispatch::run_dispatch_at;
use crate::autopilot::testutil::Fixture;
use crate::ext::cmd::CmdOutput;
use crate::store::{recovery, task_ops, worker_ops, workers};

const SOCKET: &str = "could not configure socket: Invalid argument (os error 22)";

fn se_list(repo: &str, worktree: Option<(&str, &str)>) -> CmdOutput {
    let mut items = vec![
        serde_json::json!({"id": "i0", "project_id": "se-demo", "path": repo, "is_primary": true}),
    ];
    if let Some((path, name)) = worktree {
        items.push(serde_json::json!({"id": "i1", "project_id": "se-demo",
            "path": path, "worktree": name, "branch": "kb-branch"}));
    }
    CmdOutput::ok(
        serde_json::json!({"response": {"workspaces": [{"id": "ws-1", "sections": [
            {"projects": [{"project_id": "se-demo", "blank_worktree_creation": "available",
                "items": items}]}]}]}})
        .to_string(),
    )
}

struct Board {
    f: Fixture,
    card: String,
    /// Whether `se layout run` works.
    launch: Arc<AtomicBool>,
    /// Whether `se worktree create` finds the worktree already there.
    exists: Arc<AtomicBool>,
    /// The `--worktree-name` the last create asked for.
    name: Arc<Mutex<String>>,
    wt: String,
    t0: DateTime<Utc>,
}

fn board() -> Board {
    let f = Fixture::new();
    f.settings(&[("autopilot_enabled", 1)]);
    let repo = f.project("demo", "normal");
    let repo = crate::autopilot::real_path(&repo);
    let card = f.card_in("demo", "card", "approved", "normal");
    let wt = f.dir.path().join("wt-1").to_string_lossy().into_owned();
    std::fs::create_dir_all(&wt).unwrap();
    let exists = Arc::new(AtomicBool::new(false));
    let name = Arc::new(Mutex::new(String::new()));
    let (e, n, path) = (exists.clone(), name.clone(), wt.clone());
    f.fake.on_fn("/fake/bin/se worktree create", move |spec| {
        let args: Vec<String> = spec
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        if let Some(i) = args.iter().position(|a| a == "--worktree-name") {
            *n.lock().unwrap() = args[i + 1].clone();
        }
        if e.load(Ordering::SeqCst) {
            CmdOutput::fail(
                3,
                "worktree name 'kb-x' already exists; open the existing worktree with \
                 `se worktree open PATH` instead of creating another one (conflict)",
            )
        } else {
            CmdOutput::ok(serde_json::json!({"path": path}).to_string())
        }
    });
    let (n, path, r) = (name.clone(), wt.clone(), repo.clone());
    f.fake.on_fn("/fake/bin/se workspace list", move |_| {
        let name = n.lock().unwrap().clone();
        let found = (!name.is_empty()).then_some((path.as_str(), name.as_str()));
        se_list(&r, found)
    });
    let launch = Arc::new(AtomicBool::new(false));
    let ok = launch.clone();
    f.fake.on_fn("/fake/bin/se layout run", move |_| {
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
        launch,
        exists,
        name,
        wt,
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

    fn texts(&self) -> Vec<String> {
        self.f
            .comments(&self.card)
            .into_iter()
            .map(|(_, t)| t)
            .collect()
    }

    fn sweep(&self, minutes: i64) -> Vec<String> {
        recover_start_blocks(&self.f.ctx, self.at(minutes))
    }

    /// Move the card to Blocked with `comment`, as `actor`.
    fn block(&self, actor: &str, comment: &str) {
        self.f
            .ctx
            .store
            .write(|tx| {
                task_ops::move_to(tx, &self.card, "analyst", actor, None, None, None)?;
                task_ops::move_to(tx, &self.card, "blocked", actor, Some(comment), None, None)
            })
            .unwrap();
    }

    /// The card blocked by a start that came up half way, at minute 0.
    fn half_started(&self) {
        self.f.ctx.backoff.clear(&self.card);
        run_dispatch_at(&self.f.ctx, self.at(0));
        assert_eq!(self.f.status(&self.card), "blocked");
    }
}

fn settings(f: &Fixture) -> crate::domain::settings::Settings {
    f.ctx.store.read(crate::store::settings::current).unwrap()
}

/// The 5-hour usage as `pct` %, read now, resetting in an hour.
fn read_usage(f: &Fixture, pct: f64) {
    let t = |d: i64| crate::domain::time::format_iso(Utc::now() + TimeDelta::seconds(d));
    f.usage.set(Ok(format!(
        r#"{{"five_hour":{{"utilization":{pct},"resets_at":"{}"}},
            "seven_day":{{"utilization":1.0,"resets_at":"{}"}}}}"#,
        t(3600),
        t(86_400)
    )));
    let agents = f.ctx.store.read(crate::usage::running_agents).unwrap();
    f.ctx.usage.refresh(&settings(f), agents);
}

#[test]
fn start_block_errors_are_read_from_the_three_comments() {
    let e = "boom";
    assert_eq!(
        start_block_error(&format!("autopilot: could not start a worker: {e}")),
        Some(e)
    );
    assert_eq!(
        start_block_error(&format!(
            "autopilot: could not start a worker 3 times in a row: {e}"
        )),
        Some(e)
    );
    assert_eq!(
        start_block_error(&format!(
            "autopilot: worktree /srv/wt was created but the worker did not start: {e}"
        )),
        Some(e)
    );
    assert_eq!(start_block_error("blocked by a person"), None);
    assert_eq!(start_block_error("autopilot: worker started in x"), None);
}

#[test]
fn a_half_started_socket_block_returns_to_approved() {
    let b = board();
    b.half_started();
    assert!(b.sweep(4).is_empty(), "nothing at +4 min");
    assert_eq!(b.f.status(&b.card), "blocked");
    assert_eq!(b.sweep(5), std::slice::from_ref(&b.card));
    assert_eq!(b.f.status(&b.card), "approved");
    let texts = b.texts();
    let last = texts.last().unwrap();
    assert!(
        last.starts_with(
            "↻ trying again (try 1) after: se layout run failed (4): could not configure socket"
        ),
        "{last}"
    );
    let row = b.row().expect("the episode goes on");
    assert_eq!(row.tries, 1);
    assert!(row.next_at.is_none(), "a try is running");
}

#[test]
fn an_old_three_strike_block_with_a_network_error_returns() {
    let b = board();
    b.block(
        "autopilot",
        "autopilot: could not start a worker 3 times in a row: connection reset by peer",
    );
    assert!(b.row().is_none(), "an older block has no row");
    let now = Utc::now();
    assert!(
        recover_start_blocks(&b.f.ctx, now).is_empty(),
        "waits first"
    );
    let row = b.row().expect("the sweep opens the episode");
    assert_eq!(row.tries, 0);
    assert_eq!(row.class, "network");
    assert_eq!(b.f.status(&b.card), "blocked");
    let later = now + TimeDelta::minutes(6);
    assert_eq!(
        recover_start_blocks(&b.f.ctx, later),
        std::slice::from_ref(&b.card)
    );
    assert_eq!(b.f.status(&b.card), "approved");
    assert!(
        b.texts()
            .last()
            .unwrap()
            .starts_with("↻ trying again (try 1) after: connection reset")
    );
}

#[test]
fn a_permanent_start_block_stays() {
    let b = board();
    b.block(
        "autopilot",
        "autopilot: could not start a worker 3 times in a row: worktree has uncommitted changes",
    );
    // a leftover row of an earlier wait goes
    b.f.ctx
        .store
        .write(|tx| {
            recovery::put(
                tx,
                &recovery::Episode {
                    task_id: b.card.clone(),
                    path: recovery::PATH_START.into(),
                    episode: "start".into(),
                    class: "network".into(),
                    started_at: "2026-12-01T00:00:00+00:00".into(),
                    next_at: Some("2026-12-01T00:05:00+00:00".into()),
                    ..Default::default()
                },
            )
        })
        .unwrap();
    assert!(recover_start_blocks(&b.f.ctx, Utc::now() + TimeDelta::days(1)).is_empty());
    assert_eq!(b.f.status(&b.card), "blocked");
    assert!(b.row().is_none());
    assert!(!is_recoverable_start_block(&b.f.ctx, &b.card), "cleaned up");
}

#[test]
fn a_person_moved_card_is_left_alone() {
    let b = board();
    b.block(
        "user",
        &format!("autopilot: could not start a worker: {SOCKET}"),
    );
    assert!(recover_start_blocks(&b.f.ctx, Utc::now() + TimeDelta::days(1)).is_empty());
    assert_eq!(b.f.status(&b.card), "blocked");
    assert!(b.row().is_none());
    assert!(
        !is_recoverable_start_block(&b.f.ctx, &b.card),
        "a person's block"
    );
}

#[test]
fn a_person_comment_is_not_a_start_block() {
    let b = board();
    b.block("autopilot", "autopilot: pushed the branch");
    assert!(recover_start_blocks(&b.f.ctx, Utc::now() + TimeDelta::days(1)).is_empty());
    assert_eq!(b.f.status(&b.card), "blocked");
}

#[test]
fn nothing_moves_while_automation_is_paused() {
    let b = board();
    b.half_started();
    b.f.settings(&[("automation_paused", 1)]);
    assert!(b.sweep(30).is_empty());
    assert_eq!(b.f.status(&b.card), "blocked");
}

#[test]
fn a_usage_limit_waits_for_the_usage_hold_to_clear() {
    let b = board();
    b.block(
        "autopilot",
        "autopilot: could not start a worker: You've hit your usage limit",
    );
    let now = Utc::now();
    recover_start_blocks(&b.f.ctx, now);
    assert_eq!(b.row().unwrap().class, "usage_limit");
    let due = now + TimeDelta::hours(6);
    read_usage(&b.f, 95.0);
    assert!(b.f.ctx.usage.hold(&settings(&b.f)).is_some());
    assert!(recover_start_blocks(&b.f.ctx, due).is_empty());
    assert_eq!(b.f.status(&b.card), "blocked");
    // the hold is lifted (the gate re-reads on its own schedule, so turn the limit off)
    b.f.settings(&[("usage_hold_5h", 0)]);
    assert!(b.f.ctx.usage.hold(&settings(&b.f)).is_none());
    assert_eq!(
        recover_start_blocks(&b.f.ctx, due),
        std::slice::from_ref(&b.card)
    );
}

#[test]
fn a_card_a_person_moved_out_of_blocked_is_left_alone() {
    let b = board();
    b.half_started();
    let (store, card) = (b.f.ctx.store.clone(), b.card.clone());
    store
        .write(|tx| task_ops::move_to(tx, &card, "backlog", "user", None, None, None))
        .unwrap();
    assert!(b.sweep(10).is_empty());
    assert_eq!(b.f.status(&b.card), "backlog");
}

#[test]
fn the_restarted_card_reuses_its_worktree() {
    let b = board();
    b.half_started();
    b.exists.store(true, Ordering::SeqCst);
    b.launch.store(true, Ordering::SeqCst);
    let pass = run_dispatch_at(&b.f.ctx, b.at(5));
    assert!(pass.result.contains("tried again T-001"), "{}", pass.result);
    assert_eq!(b.f.status(&b.card), "analyst", "started at once");
    let creates =
        b.f.fake
            .calls()
            .into_iter()
            .filter(|c| c.contains("worktree create"))
            .count();
    assert_eq!(creates, 2, "one create conflict, no third try");
    let launches: Vec<_> =
        b.f.fake
            .calls()
            .into_iter()
            .filter(|c| c.contains("layout run"))
            .collect();
    assert!(
        launches.last().unwrap().contains(&b.wt),
        "launched in the existing worktree: {launches:?}"
    );
    let rows = b.f.ctx.store.read(workers::running).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].worktree.as_deref(), Some(b.wt.as_str()));
    assert!(!b.name.lock().unwrap().is_empty());
    assert!(b.row().is_none(), "the worker started: the episode ends");
}

#[test]
fn the_sync_cleanup_keeps_the_half_started_worktree() {
    let b = board();
    b.half_started();
    let now = crate::domain::time::now_iso();
    let out =
        crate::autopilot::cleanup_run::cleanup_released(&b.f.ctx, &b.f.ctx.gh(), &now).unwrap();
    assert!(out.is_empty(), "{out:?}");
    assert!(
        !b.texts().iter().any(|t| t.starts_with("worktree ")),
        "{:?}",
        b.texts()
    );
    let rows =
        b.f.ctx
            .store
            .read(|c| worker_ops::pending_cleanup(c, &now))
            .unwrap();
    assert_eq!(rows.len(), 1, "the row keeps its worktree");
    assert_eq!(rows[0].worktree_cleanup, None);
    // the retry then reuses it
    b.exists.store(true, Ordering::SeqCst);
    b.launch.store(true, Ordering::SeqCst);
    run_dispatch_at(&b.f.ctx, b.at(5));
    assert_eq!(b.f.status(&b.card), "analyst");
}

#[test]
fn a_new_failure_after_the_move_back_is_not_counted_twice() {
    let b = board();
    b.half_started();
    assert_eq!(b.sweep(5), std::slice::from_ref(&b.card));
    // the dispatcher starts it again; the launch fails again (half started)
    run_dispatch_at(&b.f.ctx, b.at(5));
    assert_eq!(b.f.status(&b.card), "blocked");
    let row = b.row().unwrap();
    assert_eq!(
        row.tries, 1,
        "the sweep counted the try, the failure did not"
    );
    assert!(row.next_at.is_some());
}
