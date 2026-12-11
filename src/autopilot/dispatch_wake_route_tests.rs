//! Comment wakes (T-589, docs/BEHAVIOR.md, A.1.8 step 3): which cards a comment starts a
//! worker on, and with which target branch.

use super::tests::answer_creates;
use super::wake_tests::{autopilot_comments, board, board_with, calls, say, waiting};
use super::*;
use crate::autopilot::intake::run_intake;
use crate::domain::comment_route::{Autopilot, STARTED};
use crate::ext::cmd::CmdOutput;
use crate::store::{projects, task_ops, workers};

#[test]
fn a_worker_started_for_a_comment_gets_the_repo_target_branch() {
    // no Approved card in the project: the dispatcher's discovery leaves the target unread
    let b = board("testing");
    std::fs::remove_dir_all(&b.wt).unwrap();
    let repo =
        b.f.ctx
            .store
            .read(|c| projects::get(c, "demo"))
            .unwrap()
            .unwrap()
            .path
            .unwrap();
    b.f.fake.on(
        &format!("git -C {repo} symbolic-ref"),
        CmdOutput::ok("origin/develop\n"),
    );
    answer_creates(&b.f);
    say(&b, "please also cover the empty list");

    let r = run_dispatch(&b.f.ctx);

    assert_eq!(r.result, format!("comments: started {}", b.card));
    let brief = std::fs::read_to_string(b.f.ctx.cfg.data_dir.join(format!("briefs/{}.md", b.card)))
        .unwrap();
    assert!(brief.contains("gh pr create --base develop"), "{brief}");
    assert!(brief.contains("never push to develop"), "{brief}");
    assert!(!brief.contains("--base main"), "{brief}");
}

#[test]
fn a_card_the_autopilot_never_worked_on_is_left_to_whoever_works_it() {
    // an interactive session moved it to Testing; the autopilot never had a worker on it
    let b = board("testing");
    b.f.ctx
        .store
        .write(|tx| {
            tx.execute("DELETE FROM workers WHERE task_id=?1", [&b.card])?;
            Ok(())
        })
        .unwrap();
    answer_creates(&b.f);
    say(&b, "LGTM");

    let r = run_dispatch(&b.f.ctx);

    assert_eq!(r.result, "nothing to start");
    assert_eq!(b.f.status(&b.card), "testing", "not claimed");
    assert!(calls(&b, "worktree create").is_empty(), "no worker started");
    assert!(waiting(&b).is_empty());
    let notes: Vec<String> =
        b.f.comments(&b.card)
            .into_iter()
            .filter(|(a, _)| a != "user")
            .map(|(_, t)| t)
            .collect();
    assert_eq!(
        notes,
        ["💬 noted, no worker woken: the autopilot has not worked on the card"]
    );
    assert!(!autopilot_comments(&b).iter().any(|t| t == STARTED));
    assert!(
        b.f.ctx
            .store
            .read(|c| workers::current(c, &b.card))
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_comment_queued_before_the_worker_row_went_away_is_noted_by_the_dispatcher() {
    let b = board("in_progress");
    say(&b, "one more thing");
    assert_eq!(waiting(&b).len(), 1);
    b.f.ctx
        .store
        .write(|tx| {
            tx.execute("DELETE FROM workers WHERE task_id=?1", [&b.card])?;
            Ok(())
        })
        .unwrap();

    let r = run_dispatch(&b.f.ctx);

    assert_eq!(r.result, "nothing to start");
    assert_eq!(b.f.status(&b.card), "in_progress");
    assert!(waiting(&b).is_empty());
    assert_eq!(
        autopilot_comments(&b),
        ["💬 noted, no worker woken: the autopilot has not worked on the card"]
    );
    // a later comment is noted by the intake and wakes nothing either
    b.f.ctx
        .store
        .write(|tx| task_ops::comment(tx, &b.card, "and another", "user"))
        .unwrap();
    run_intake(&b.f.ctx, Autopilot::On).unwrap();
    assert!(waiting(&b).is_empty());
}

#[test]
fn a_project_without_a_workspace_queues_the_comment_once() {
    // se knows the repo but no workspace holds it: a new worker cannot start (T-612)
    let b = board_with("testing", |repo| {
        CmdOutput::ok(
            serde_json::json!({"workspaces": [{"project_id": "se-demo",
                "path": crate::autopilot::real_path(repo), "is_primary": true}]})
            .to_string(),
        )
    });
    std::fs::remove_dir_all(&b.wt).unwrap();
    answer_creates(&b.f);
    say(&b, "please also cover the empty list");

    let r = run_dispatch(&b.f.ctx);
    assert_eq!(r.result, format!("comments: queued {}", b.card));
    run_dispatch(&b.f.ctx);

    assert!(calls(&b, "worktree create").is_empty());
    assert_eq!(
        autopilot_comments(&b),
        [
            "⏳ queued: its project cannot start workers: no super.engineering project or \
          workspace; your comment goes to a worker once one can run"
        ],
        "said once"
    );
    assert_eq!(waiting(&b).len(), 1, "never dropped");
    assert_eq!(b.f.status(&b.card), "testing");
}
