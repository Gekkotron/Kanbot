//! The sweep of review checkouts left by runners that died (T-750), on a real runs dir with
//! the queue's job rows and a [`FakeCmd`] for git.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chrono::{TimeDelta, Utc};

use super::{Checkout, QUIET_BEFORE_REMOVAL, orphans, recently_active, repo_of, scan};
use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::time::format_iso;
use crate::ext::FakeCmd;
use crate::ext::cmd::CmdOutput;
use crate::review::fixture::{Fx, STARTED};
use crate::review::queue::{ReviewService, Submitted};
use crate::review::serve::sweep;
use crate::store::task_ops;

const TIMEOUT: &str = "review: claude timed out";

const GITDIR: &str = "gitdir: /repo/.git/worktrees/wt\n";
const RUN: &str = "review-20261215T173457Z";

/// A review checkout as git leaves it: `<runs>/<card>/<run>/wt` with its `.git` file, in a
/// run dir untouched for two hours.
fn checkout(runs: &Path, card: &str, run: &str) -> PathBuf {
    let wt = runs.join(card).join(run).join("wt");
    fs::create_dir_all(&wt).unwrap();
    fs::write(wt.join(".git"), GITDIR).unwrap();
    age(wt.parent().unwrap(), Duration::from_secs(2 * 60 * 60));
    wt
}

/// Set the mtime of `run_dir` and of every entry in it to `by` ago.
fn age(run_dir: &Path, by: Duration) {
    let then = SystemTime::now() - by;
    for e in fs::read_dir(run_dir).unwrap() {
        fs::File::open(e.unwrap().path())
            .unwrap()
            .set_modified(then)
            .unwrap();
    }
    fs::File::open(run_dir).unwrap().set_modified(then).unwrap();
}

fn runs(fx: &Fx) -> PathBuf {
    fx.dir.path().join("runs")
}

/// A service after a restart: no child of its own, the job followed by pid and start time.
fn restarted(fx: &Fx, ps_answer: &str) -> (Arc<FakeCmd>, Arc<ReviewService>) {
    let fake = Arc::new(FakeCmd::new());
    fake.hold_detached();
    fake.on("ps -o lstart= -p 4000", CmdOutput::ok(ps_answer));
    fake.on("git -C /repo worktree", CmdOutput::ok(""));
    let svc = Fx::service(&fx.store, &fake, &fx.hub, fx.dir.path());
    (fake, svc)
}

fn worktree_calls(fake: &FakeCmd) -> Vec<String> {
    fake.calls()
        .into_iter()
        .filter(|c| c.contains("worktree"))
        .collect()
}

#[test]
fn scan_finds_the_review_checkouts_and_nothing_else() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    let a = checkout(r, "T-1", RUN);
    let b = checkout(r, "T-2", "review-20261209T201738Z");
    // A worker-like `wt` at card level, a run dir with no `wt`, and a file at top level.
    checkout(r, "T-1", "worker");
    fs::create_dir_all(r.join("T-3").join(RUN)).unwrap();
    fs::write(r.join("fix-brief.md"), "brief").unwrap();
    let mut got: Vec<PathBuf> = scan(r).into_iter().map(|c| c.wt).collect();
    got.sort();
    let mut want = vec![a, b];
    want.sort();
    assert_eq!(got, want);
}

#[test]
fn orphans_are_the_checkouts_whose_card_has_no_live_runner() {
    let found = vec![
        Checkout {
            card: "T-1".into(),
            wt: "/r/T-1/review-a/wt".into(),
        },
        Checkout {
            card: "T-2".into(),
            wt: "/r/T-2/review-b/wt".into(),
        },
    ];
    let live = HashSet::from(["T-1".to_string()]);
    let got = orphans(found, &live);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].card, "T-2");
}

#[test]
fn repo_of_reads_the_repo_from_the_git_file_of_the_checkout() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("wt");
    fs::create_dir_all(&wt).unwrap();
    fs::write(wt.join(".git"), "gitdir: /r/.git/worktrees/wt\n").unwrap();
    assert_eq!(repo_of(&wt), Some(PathBuf::from("/r")));
    fs::write(wt.join(".git"), "gitdir: /elsewhere/wt\n").unwrap();
    assert_eq!(repo_of(&wt), None);
    fs::remove_file(wt.join(".git")).unwrap();
    assert_eq!(repo_of(&wt), None);
}

#[test]
fn repo_of_resolves_a_relative_gitdir_against_the_checkout() {
    // `worktree.useRelativePaths` (git 2.48+) writes the gitdir relative to the checkout.
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("runs").join("T-1").join(RUN).join("wt");
    fs::create_dir_all(&wt).unwrap();
    fs::write(
        wt.join(".git"),
        "gitdir: ../../../../repo/.git/worktrees/wt\n",
    )
    .unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    assert_eq!(repo_of(&wt), Some(root.join("repo")));
    fs::write(wt.join(".git"), "gitdir: ../../../../elsewhere/wt\n").unwrap();
    assert_eq!(repo_of(&wt), None);
}

#[test]
fn a_run_without_a_live_runner_is_removed_and_pruned() {
    let fx = Fx::new();
    let wt = checkout(&runs(&fx), "T-2", RUN);
    fx.fake.on("git -C /repo worktree", CmdOutput::ok(""));
    assert_eq!(fx.svc.sweep_orphaned_checkouts(), 1);
    let calls = worktree_calls(&fx.fake);
    assert_eq!(
        calls,
        [
            format!("git -C /repo worktree remove --force {}", wt.display()),
            "git -C /repo worktree prune".to_string(),
        ]
    );
}

#[test]
fn a_running_review_keeps_its_checkout() {
    let fx = Fx::new();
    fx.card("T-1");
    fx.fake.on("ps -o lstart= -p 4000", CmdOutput::ok(STARTED));
    assert_eq!(fx.submit("T-1"), Submitted::Started);
    let wt = checkout(&runs(&fx), "T-1", RUN);
    assert_eq!(fx.svc.sweep_orphaned_checkouts(), 0);
    assert!(worktree_calls(&fx.fake).is_empty());
    assert!(wt.exists());
}

#[test]
fn after_a_restart_the_pid_and_start_time_of_the_job_decide() {
    let fx = Fx::new();
    fx.card("T-1");
    fx.fake.on("ps -o lstart= -p 4000", CmdOutput::ok(STARTED));
    assert_eq!(fx.submit("T-1"), Submitted::Started);
    let wt = checkout(&runs(&fx), "T-1", RUN);

    // The same pid still started then: the runner lives, its checkout stays.
    let (fake, svc) = restarted(&fx, STARTED);
    assert_eq!(svc.sweep_orphaned_checkouts(), 0);
    assert!(worktree_calls(&fake).is_empty());
    assert!(wt.exists());

    // The pid was reused by another process: the runner is gone, its checkout goes.
    let (fake, svc) = restarted(&fx, "Tue Jan  1 00:00:00 2030\n");
    assert_eq!(svc.sweep_orphaned_checkouts(), 1);
    assert_eq!(worktree_calls(&fake).len(), 2);
}

#[test]
fn a_worker_worktree_is_never_touched() {
    let fx = Fx::new();
    // A worktree directly under the card dir, and one in a run dir that is not a review's.
    let direct = runs(&fx).join("T-2").join("wt");
    fs::create_dir_all(&direct).unwrap();
    fs::write(direct.join(".git"), GITDIR).unwrap();
    checkout(&runs(&fx), "T-2", "worker");
    assert_eq!(fx.svc.sweep_orphaned_checkouts(), 0);
    assert!(direct.exists());
    assert!(worktree_calls(&fx.fake).is_empty());
}

#[test]
fn a_failed_remove_is_tried_again_by_the_next_sweep() {
    let fx = Fx::new();
    checkout(&runs(&fx), "T-2", RUN);
    fx.fake.once(
        "git -C /repo worktree remove",
        CmdOutput::fail(128, "fatal: contains modified files\n"),
    );
    fx.fake.on("git -C /repo worktree", CmdOutput::ok(""));
    assert_eq!(fx.svc.sweep_orphaned_checkouts(), 0);
    assert_eq!(fx.svc.sweep_orphaned_checkouts(), 1);
    let removes = worktree_calls(&fx.fake)
        .into_iter()
        .filter(|c| c.contains("worktree remove"))
        .count();
    assert_eq!(removes, 2);
}

#[test]
fn recently_active_reads_the_run_dir_and_its_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = checkout(tmp.path(), "T-1", RUN);
    let run_dir = wt.parent().unwrap();
    let now = SystemTime::now();
    assert!(!recently_active(&wt, now, QUIET_BEFORE_REMOVAL));
    // The runner appends to its log: the run dir is active again.
    fs::write(run_dir.join("runner.log"), "step\n").unwrap();
    assert!(recently_active(
        &wt,
        SystemTime::now(),
        QUIET_BEFORE_REMOVAL
    ));
    age(run_dir, Duration::from_secs(2 * 60 * 60));
    assert!(!recently_active(
        &wt,
        SystemTime::now(),
        QUIET_BEFORE_REMOVAL
    ));
    // Only an entry changed (the run dir itself keeps its old mtime).
    fs::write(run_dir.join("runner.log"), "step\nstep\n").unwrap();
    fs::File::open(run_dir)
        .unwrap()
        .set_modified(now - Duration::from_secs(2 * 60 * 60))
        .unwrap();
    assert!(recently_active(
        &wt,
        SystemTime::now(),
        QUIET_BEFORE_REMOVAL
    ));
}

#[test]
fn a_recently_active_run_is_kept_even_without_a_running_job() {
    // The tick may already have finished the job row on a misread `ps`: the runner still
    // writes into its run dir, so its checkout stays.
    let fx = Fx::new();
    let wt = checkout(&runs(&fx), "T-2", RUN);
    fs::write(wt.parent().unwrap().join("runner.log"), "step\n").unwrap();
    fx.fake.on("git -C /repo worktree", CmdOutput::ok(""));
    assert_eq!(fx.svc.sweep_orphaned_checkouts(), 0);
    assert!(worktree_calls(&fx.fake).is_empty());
    assert!(wt.exists());
}

#[test]
fn a_ps_that_cannot_tell_keeps_the_checkout_after_a_restart() {
    let fx = Fx::new();
    fx.card("T-1");
    fx.fake.on("ps -o lstart= -p 4000", CmdOutput::ok(STARTED));
    assert_eq!(fx.submit("T-1"), Submitted::Started);
    let wt = checkout(&runs(&fx), "T-1", RUN);
    let timed_out = CmdOutput {
        code: None,
        timed_out: true,
        ..CmdOutput::default()
    };
    let cannot_tell = [
        None, // `ps` could not start (a fork failure such as EAGAIN)
        Some(timed_out),
        Some(CmdOutput::fail(1, "ps: Resource temporarily unavailable\n")),
        Some(CmdOutput::fail(2, "")),
    ];
    for answer in cannot_tell {
        let fake = Arc::new(FakeCmd::new());
        match &answer {
            Some(out) => fake.on("ps -o lstart= -p 4000", out.clone()),
            None => fake.missing("ps"),
        };
        fake.on("git -C /repo worktree", CmdOutput::ok(""));
        let svc = Fx::service(&fx.store, &fake, &fx.hub, fx.dir.path());
        assert_eq!(svc.sweep_orphaned_checkouts(), 0, "{answer:?}");
        assert!(worktree_calls(&fake).is_empty(), "{answer:?}");
        assert!(wt.exists());
    }
}

#[test]
fn a_ps_that_finds_no_such_pid_removes_the_checkout_after_a_restart() {
    let fx = Fx::new();
    fx.card("T-1");
    fx.fake.on("ps -o lstart= -p 4000", CmdOutput::ok(STARTED));
    assert_eq!(fx.submit("T-1"), Submitted::Started);
    checkout(&runs(&fx), "T-1", RUN);
    // `ps -p` of a pid with no process: exit 1 and no output at all.
    let fake = Arc::new(FakeCmd::new());
    fake.on("ps -o lstart= -p 4000", CmdOutput::fail(1, ""));
    fake.on("git -C /repo worktree", CmdOutput::ok(""));
    let svc = Fx::service(&fx.store, &fake, &fx.hub, fx.dir.path());
    assert_eq!(svc.sweep_orphaned_checkouts(), 1);
    assert_eq!(worktree_calls(&fake).len(), 2);
}

#[test]
fn the_periodic_sweep_removes_a_dead_checkout_before_the_retry_restarts_its_card() {
    // The retry makes the card live again: a sweep run after it would keep the old checkout.
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    fx.store
        .write(|tx| {
            task_ops::move_to(tx, &id, "blocked", REVIEW_ACTOR, Some(TIMEOUT), None, None)?;
            tx.execute(
                "UPDATE task_history SET ts=?2 WHERE task_id=?1",
                rusqlite::params![id, format_iso(Utc::now() - TimeDelta::minutes(10))],
            )?;
            Ok(())
        })
        .unwrap();
    let wt = checkout(&runs(&fx), &id, RUN);
    fx.fake.hold_detached();
    fx.fake.on("git -C /repo worktree", CmdOutput::ok(""));
    sweep(&fx.svc);
    assert_eq!(fx.spawned(), [format!("/opt/kanbot review {id} button")]);
    assert_eq!(fx.task(&id).status, "testing");
    assert_eq!(
        worktree_calls(&fx.fake)[0],
        format!("git -C /repo worktree remove --force {}", wt.display())
    );
}
