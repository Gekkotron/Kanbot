//! The sweep of review checkouts left by runners that died (T-750), on a real runs dir with
//! the queue's job rows and a [`FakeCmd`] for git.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{Checkout, orphans, repo_of, scan};
use crate::ext::FakeCmd;
use crate::ext::cmd::CmdOutput;
use crate::review::fixture::{Fx, STARTED};
use crate::review::queue::{ReviewService, Submitted};

const GITDIR: &str = "gitdir: /repo/.git/worktrees/wt\n";
const RUN: &str = "review-20261215T173457Z";

/// A review checkout as git leaves it: `<runs>/<card>/<run>/wt` with its `.git` file.
fn checkout(runs: &Path, card: &str, run: &str) -> PathBuf {
    let wt = runs.join(card).join(run).join("wt");
    fs::create_dir_all(&wt).unwrap();
    fs::write(wt.join(".git"), GITDIR).unwrap();
    wt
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
