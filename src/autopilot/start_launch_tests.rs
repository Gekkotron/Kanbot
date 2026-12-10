//! The two-step start and its failures (docs/BEHAVIOR.md, A.1.8, step 4).

use super::tests::{Case, case, created, rows, start};
use super::*;
use crate::autopilot::launch::LAUNCH_TRIES;
use crate::ext::cmd::CmdOutput;

const FORBIDDEN: &str = "se worktree create must run from a verified super.engineering-launched \
                         agent session (forbidden)";

fn launched(c: &Case) {
    c.f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"terminal:9"}}"#),
    );
}

fn listing(c: &Case, name: &str) -> CmdOutput {
    CmdOutput::ok(
        serde_json::json!({"response": {"workspaces": [{"id": "ws-1", "sections": [
            {"projects": [{"project_id": "se-1", "blank_worktree_creation": "available",
                "items": [
                    {"id": "i0", "project_id": "se-1", "path": "/srv/repo", "is_primary": true},
                    {"id": "i1", "project_id": "se-1", "path": c.wt, "worktree": name,
                     "branch": "kb-branch"}]}]}]}]}})
        .to_string(),
    )
}

fn calls_with(c: &Case, what: &str) -> usize {
    c.f.fake.calls().iter().filter(|l| l.contains(what)).count()
}

#[test]
fn the_path_comes_from_the_create_answer_and_the_agent_is_launched_there() {
    let c = case("Add the thing");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    launched(&c);
    c.f.fake.on("git -C", CmdOutput::ok("main\n"));
    assert!(matches!(start(&c), Start::Started(_)));
    assert_eq!(calls_with(&c, "workspace list"), 0);
    assert_eq!(rows(&c)[0].target.as_deref(), Some("terminal:9"));
}

#[test]
fn without_a_path_in_the_answer_the_workspace_list_gives_path_and_branch() {
    let c = case("Add the thing");
    let name = format!("kb-{}-add-the-thing", c.cand.card_id.to_lowercase());
    c.f.fake.on(
        "/fake/bin/se worktree create",
        CmdOutput::ok(r#"{"ok":true}"#),
    );
    c.f.fake
        .on("/fake/bin/se workspace list", listing(&c, &name));
    launched(&c);
    assert!(matches!(start(&c), Start::Started(_)));
    let calls = c.f.fake.calls();
    assert!(calls[0].contains("worktree create") && calls[1].ends_with("workspace list --json"));
    assert!(calls[2].starts_with(&format!("/fake/bin/se layout run tabs --worktree {}", c.wt)));
    assert_eq!(calls.len(), 3, "the branch comes from the list, not git");
    let row = &rows(&c)[0];
    assert_eq!(row.worktree.as_deref(), Some(c.wt.as_str()));
    assert_eq!(row.branch.as_deref(), Some("kb-branch"));
}

#[test]
fn the_list_is_read_again_while_the_worktree_is_not_there_yet() {
    let c = case("Add the thing");
    let name = format!("kb-{}-add-the-thing", c.cand.card_id.to_lowercase());
    c.f.fake
        .on("/fake/bin/se worktree create", CmdOutput::ok("{}"));
    c.f.fake.once(
        "/fake/bin/se workspace list",
        CmdOutput::ok(r#"{"workspaces":[]}"#),
    );
    c.f.fake
        .on("/fake/bin/se workspace list", listing(&c, &name));
    launched(&c);
    assert!(matches!(start(&c), Start::Started(_)));
    assert_eq!(calls_with(&c, "workspace list"), 2);
}

#[test]
fn a_worktree_that_never_shows_up_is_a_start_failure() {
    let c = case("Ghost");
    c.f.fake
        .on("/fake/bin/se worktree create", CmdOutput::ok("{}"));
    c.f.fake.on(
        "/fake/bin/se workspace list",
        CmdOutput::ok(r#"{"workspaces":[]}"#),
    );
    let out = start(&c);
    assert!(
        matches!(&out, Start::Failed(m) if m.contains("not found in super.engineering")),
        "{out:?}"
    );
    assert_eq!(calls_with(&c, "workspace list"), 3);
    assert_eq!(calls_with(&c, "layout run"), 0);
    let id = &c.cand.card_id;
    assert_eq!(c.f.status(id), "approved");
    assert!(rows(&c).is_empty());
    assert!(
        c.f.comments(id)
            .pop()
            .unwrap()
            .1
            .starts_with("autopilot: could not start a worker:")
    );
}

#[test]
fn a_launch_failure_after_the_create_blocks_the_card_and_is_not_retried() {
    let c = case("Half started");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::fail(2, "no such provider"),
    );
    let out = start(&c);
    assert!(matches!(out, Start::HalfStarted(_)), "{out:?}");
    let id = &c.cand.card_id;
    assert_eq!(c.f.status(id), "blocked");
    let row = &rows(&c)[0];
    assert_eq!(row.state, WorkerState::Blocked);
    assert_eq!(row.worktree.as_deref(), Some(c.wt.as_str()));
    let comment = c.f.comments(id).pop().unwrap().1;
    assert!(comment.contains(&c.wt), "{comment}");
    assert!(
        comment.contains("se layout run failed (2): no such provider"),
        "{comment}"
    );
    assert!(
        !c.f.ctx.backoff.skip(id),
        "not a back-off case: a human decides"
    );
    // another pass does not start it again: the card is not Approved any more
    assert!(matches!(start(&c), Start::Skipped(_)));
    assert_eq!(calls_with(&c, "worktree create"), 1);
}

#[test]
fn a_refusal_from_se_puts_the_card_back_silently() {
    let c = case("Forbidden");
    c.f.fake.on(
        "/fake/bin/se worktree create",
        CmdOutput::fail(3, FORBIDDEN),
    );
    let out = start(&c);
    assert!(
        matches!(&out, Start::SeRefused(m) if m.contains("forbidden")),
        "{out:?}"
    );
    let id = &c.cand.card_id;
    assert_eq!(c.f.status(id), "approved");
    assert!(rows(&c).is_empty());
    let comments = c.f.comments(id);
    assert_eq!(comments.len(), 1, "only the claim comment: {comments:?}");
    assert!(
        !c.f.ctx.backoff.skip(id),
        "a refusal is not the card's failure"
    );
}

#[test]
fn a_worktree_left_by_an_earlier_attempt_is_reused() {
    let c = case("Add the thing");
    let name = format!("kb-{}-add-the-thing", c.cand.card_id.to_lowercase());
    c.f.fake.on(
        "/fake/bin/se worktree create",
        CmdOutput::fail(
            3,
            "worktree name 'kb-t-1-x' already exists; open the existing worktree with \
             `se worktree open PATH` instead of creating another one (conflict)",
        ),
    );
    c.f.fake
        .on("/fake/bin/se workspace list", listing(&c, &name));
    launched(&c);
    c.f.fake.on("git -C", CmdOutput::ok("kb-branch"));
    assert!(
        matches!(start(&c), Start::Started(_)),
        "the old worktree is used"
    );
    let calls = c.f.fake.calls();
    assert!(calls[2].starts_with(&format!("/fake/bin/se layout run tabs --worktree {}", c.wt)));
    assert_eq!(rows(&c)[0].worktree.as_deref(), Some(c.wt.as_str()));
}

#[test]
fn a_create_failure_without_a_leftover_worktree_is_still_a_start_failure() {
    let c = case("Add the thing");
    c.f.fake
        .on("/fake/bin/se worktree create", CmdOutput::fail(1, "boom"));
    c.f.fake
        .on("/fake/bin/se workspace list", listing(&c, "kb-other"));
    assert!(matches!(start(&c), Start::Failed(_)));
    assert_eq!(calls_with(&c, "layout run"), 0);
}

#[test]
fn the_brief_is_passed_as_the_prompt_text() {
    let c = case("Add the thing");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    launched(&c);
    c.f.fake.on("git -C", CmdOutput::ok("b"));
    assert!(matches!(start(&c), Start::Started(_)));
    let run =
        c.f.fake
            .calls()
            .into_iter()
            .find(|l| l.contains("layout run"))
            .unwrap();
    assert!(!run.contains("--from-file"), "{run}");
    assert!(
        run.contains("--prompt ") && run.contains("Add the thing"),
        "{run}"
    );
}

const SOCKET: &str = "could not configure socket: Invalid argument (os error 22)";

#[test]
fn a_transient_launch_failure_is_retried_in_the_same_worktree() {
    let c = case("Hiccup");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake
        .once("/fake/bin/se layout run", CmdOutput::fail(4, SOCKET));
    launched(&c);
    c.f.fake.on("git -C", CmdOutput::ok("main\n"));
    let out = start(&c);
    assert!(matches!(out, Start::Started(_)), "{out:?}");
    assert_eq!(calls_with(&c, "worktree create"), 1, "no second worktree");
    let runs: Vec<String> =
        c.f.fake
            .calls()
            .into_iter()
            .filter(|l| l.contains("layout run"))
            .collect();
    assert_eq!(runs.len(), 2);
    let here = format!("--worktree {} ", c.wt);
    assert!(runs.iter().all(|r| r.contains(&here)), "{runs:?}");
    let id = &c.cand.card_id;
    assert_eq!(c.f.status(id), "analyst");
    assert!(
        c.f.comments(id)
            .iter()
            .all(|(_, t)| !t.contains("did not start")),
        "no block comment"
    );
    let row = &rows(&c)[0];
    assert_eq!(row.state, WorkerState::Running);
    assert_eq!(row.worktree.as_deref(), Some(c.wt.as_str()));
}

#[test]
fn transient_launch_failures_block_the_card_once_after_the_last_try() {
    let c = case("Hiccups");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake
        .on("/fake/bin/se layout run", CmdOutput::fail(4, SOCKET));
    let out = start(&c);
    assert!(matches!(out, Start::HalfStarted(_)), "{out:?}");
    assert_eq!(calls_with(&c, "layout run"), LAUNCH_TRIES as usize);
    assert_eq!(calls_with(&c, "worktree create"), 1);
    let id = &c.cand.card_id;
    assert_eq!(c.f.status(id), "blocked");
    let blocks: Vec<String> =
        c.f.comments(id)
            .into_iter()
            .map(|(_, t)| t)
            .filter(|t| t.contains("did not start"))
            .collect();
    assert_eq!(blocks.len(), 1, "{blocks:?}");
    assert!(blocks[0].contains(SOCKET), "{}", blocks[0]);
    assert!(
        blocks[0].contains(&format!("{LAUNCH_TRIES} tries")),
        "{}",
        blocks[0]
    );
    let row = &rows(&c)[0];
    assert_eq!(row.state, WorkerState::Blocked);
    assert_eq!(row.worktree.as_deref(), Some(c.wt.as_str()));
}

#[test]
fn a_non_transient_launch_failure_blocks_after_one_try() {
    let c = case("Half started");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::fail(2, "no such provider"),
    );
    assert!(matches!(start(&c), Start::HalfStarted(_)));
    assert_eq!(calls_with(&c, "layout run"), 1);
    let comment = c.f.comments(&c.cand.card_id).pop().unwrap().1;
    assert!(!comment.contains("tries"), "{comment}");
}
