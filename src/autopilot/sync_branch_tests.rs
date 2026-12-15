//! The sync's PR lookup by branch (docs/BEHAVIOR.md, A.1.3 step 5): the checked-out
//! branch first, unless it is a shared one, then the recorded `workers.branch`.

use super::*;
use crate::autopilot::sync_fixture::*;
use crate::ext::cmd::CmdOutput;

/// The worktree's checked-out branch for the PR lookup, then `gh pr view` of [`PR`].
fn pr_on_branch(s: &Setup, checked_out: &str, pr_branch: &str) {
    s.f.fake.on(
        &format!("git -C {} rev-parse --abbrev-ref HEAD", s.wt),
        CmdOutput::ok(format!("{checked_out}\n")),
    );
    s.f.fake.on(
        &format!("gh pr list --head {pr_branch}"),
        CmdOutput::ok(format!(r#"[{{"url":"{PR}"}}]"#)),
    );
    s.f.fake.on(
        &format!("gh pr view {PR}"),
        CmdOutput::ok(r#"{"number":7,"state":"OPEN","statusCheckRollup":[]}"#),
    );
    s.f.fake.on("gh auth token", CmdOutput::ok("tok"));
}

#[test]
fn the_pr_is_found_on_the_branch_the_worker_switched_to() {
    let s = setup();
    agent_rules(&s, "idle", "done");
    pr_on_branch(&s, "fix/renamed", "fix/renamed");
    run_sync(&s.f.ctx);
    let st = status(&s).unwrap();
    assert_eq!((st.pr_url.as_deref(), st.pr_number), (Some(PR), Some(7)));
    assert!(
        !s.f.fake
            .calls()
            .iter()
            .any(|c| c.starts_with("gh pr list --head feat/x")),
        "the recorded branch is not asked once the checked-out one is known"
    );
}

#[test]
fn a_pr_left_on_the_recorded_branch_is_still_found_after_a_switch() {
    let s = setup();
    agent_rules(&s, "idle", "done");
    s.f.fake
        .on("gh pr list --head fix/renamed", CmdOutput::ok("[]"));
    pr_on_branch(&s, "fix/renamed", "feat/x");
    run_sync(&s.f.ctx);
    assert_eq!(status(&s).unwrap().pr_url.as_deref(), Some(PR));
}

#[test]
fn a_detached_head_falls_back_to_the_recorded_branch() {
    let s = setup();
    agent_rules(&s, "idle", "done");
    pr_on_branch(&s, "HEAD", "feat/x");
    run_sync(&s.f.ctx);
    assert_eq!(status(&s).unwrap().pr_url.as_deref(), Some(PR));
}

#[test]
fn a_worktree_gone_from_disk_gets_no_branch_lookup() {
    let s = setup();
    agent_rules(&s, "idle", "done");
    pr_on_branch(&s, "fix/renamed", "fix/renamed");
    std::fs::remove_dir(&s.wt).unwrap();
    let msg = run_sync(&s.f.ctx);
    assert_eq!(msg, "synced 1 card(s)");
    let calls = s.f.fake.calls();
    assert!(
        !calls
            .iter()
            .any(|c| c.starts_with("gh pr list") || c.starts_with("git ")),
        "{calls:?}"
    );
    assert_eq!(status(&s).unwrap().pr_url, None);
}

#[test]
fn a_worktree_gone_from_disk_still_follows_a_known_pr() {
    let s = setup();
    agent_rules(&s, "idle", "done");
    pr_on_branch(&s, "fix/renamed", "fix/renamed");
    s.f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE workers SET pr=?1 WHERE id=?2",
                rusqlite::params![PR, s.worker],
            )?;
            Ok(())
        })
        .unwrap();
    std::fs::remove_dir(&s.wt).unwrap();
    run_sync(&s.f.ctx);
    let st = status(&s).unwrap();
    assert_eq!((st.pr_url.as_deref(), st.pr_number), (Some(PR), Some(7)));
}

/// The `gh pr list` calls of the pass, by branch.
fn listed(s: &Setup) -> Vec<String> {
    s.f.fake
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("gh pr list --head "))
        .collect()
}

const RELEASE_PR: &str = "https://github.com/o/r/pull/1";

#[test]
fn a_worktree_on_a_shared_branch_does_not_take_its_release_pr() {
    for shared in ["main", "master", "develop"] {
        let s = setup();
        agent_rules(&s, "idle", "done");
        // `develop` has the repo's develop→main release PR; the worker's own branch has its PR
        s.f.fake.on(
            &format!("gh pr list --head {shared}"),
            CmdOutput::ok(format!(r#"[{{"url":"{RELEASE_PR}"}}]"#)),
        );
        pr_on_branch(&s, shared, "feat/x");
        run_sync(&s.f.ctx);
        assert_eq!(status(&s).unwrap().pr_url.as_deref(), Some(PR), "{shared}");
        assert!(
            listed(&s).iter().all(|c| !c.contains(shared)),
            "{shared}: {:?}",
            listed(&s)
        );
    }
}

#[test]
fn a_worktree_on_the_repo_target_branch_does_not_take_its_pr() {
    let s = setup();
    agent_rules(&s, "idle", "done");
    s.f.fake.on(
        &format!(
            "git -C {} symbolic-ref --short refs/remotes/origin/HEAD",
            s.wt
        ),
        CmdOutput::ok("origin/trunk\n"),
    );
    s.f.fake.on(
        "gh pr list --head trunk",
        CmdOutput::ok(format!(r#"[{{"url":"{RELEASE_PR}"}}]"#)),
    );
    pr_on_branch(&s, "trunk", "feat/x");
    run_sync(&s.f.ctx);
    assert_eq!(status(&s).unwrap().pr_url.as_deref(), Some(PR));
    assert_eq!(
        listed(&s),
        ["gh pr list --head feat/x --json url --limit 1"]
    );
}

#[test]
fn the_target_branch_is_not_asked_while_the_worker_stays_on_its_branch() {
    let s = setup();
    agent_rules(&s, "idle", "done");
    pr_on_branch(&s, "feat/x", "feat/x");
    run_sync(&s.f.ctx);
    assert_eq!(status(&s).unwrap().pr_url.as_deref(), Some(PR));
    assert!(
        !s.f.fake.calls().iter().any(|c| c.contains("symbolic-ref")),
        "{:?}",
        s.f.fake.calls()
    );
}
