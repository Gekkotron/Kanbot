//! The runner's commits for a fixer that cannot commit (Codex, Gemini): add, commit with a
//! subject by round kind, push; the merge the runner starts for it (docs/BEHAVIOR.md, A.2.11).

use super::*;

#[test]
fn a_fixer_whose_edits_the_runner_commits_gets_add_commit_then_push() {
    let h = Harness::new();
    let reviewer = FakeAgent::new(
        Provider::Claude,
        vec![Ok(out(&important())), Ok(out(CLEAN))],
    );
    let codex = FakeAgent::clean(Provider::Codex);
    assert_eq!(h.run_with_agents(Mode::Auto, None, &reviewer, &codex), 0);
    assert_eq!(codex.fix_calls.get(), 1);
    let calls = h.calls();
    let pos = |needle: &str| {
        calls
            .iter()
            .position(|c| c.contains(needle))
            .unwrap_or_else(|| panic!("no call with {needle}: {calls:?}"))
    };
    let (add, commit, push) = (
        pos("add -A"),
        pos(" commit -m "),
        pos(" push --no-verify origin"),
    );
    assert!(add < commit && commit < push, "{calls:?}");
    assert!(calls[commit].contains("fix: review findings, round 1 (Codex)"));
    assert!(calls[commit].contains("Co-Authored-By: Codex <noreply@openai.com>"));
    assert!(
        h.comments()
            .iter()
            .any(|c| c.starts_with("🔧 fix round 1:"))
    );
}

#[test]
fn a_fixer_that_cannot_run_git_gets_the_merge_started_by_the_runner() {
    let h = Harness::new();
    h.world().mergeable = ["MERGEABLE", "CONFLICTING", "MERGEABLE"]
        .map(String::from)
        .into();
    let reviewer = FakeAgent::clean(Provider::Claude);
    let codex = FakeAgent::clean(Provider::Codex);
    assert_eq!(h.run_with_agents(Mode::Auto, None, &reviewer, &codex), 0);
    assert_eq!(h.moves()[0].0, "done");
    let brief = codex.briefs.borrow()[0].clone();
    assert!(
        brief.starts_with(
            "This PR conflicts with main. A merge of origin/main into this checkout is in progress"
        ),
        "{brief}"
    );
    assert!(brief.contains("Do not run git"), "{brief}");
    let calls = h.calls();
    let pos = |needle: &str| {
        calls
            .iter()
            .position(|c| c.contains(needle))
            .unwrap_or_else(|| panic!("no call with {needle}: {calls:?}"))
    };
    let (fetch, merge, commit, push) = (
        pos(" fetch origin +refs/heads/main:"),
        pos(" merge --no-edit origin/main"),
        pos(" commit -m "),
        pos(" push --no-verify origin"),
    );
    assert!(
        fetch < merge && merge < commit && commit < push,
        "{calls:?}"
    );
    assert!(!h.world().merging, "the runner concluded the merge");
    assert!(
        calls[commit].contains("merge: resolve conflicts with main, round 1 (Codex)"),
        "{}",
        calls[commit]
    );
}

/// The command line of the runner's commit for a fixer that cannot commit.
fn runner_commit(h: &Harness) -> String {
    h.calls()
        .into_iter()
        .find(|c| c.contains(" commit -m "))
        .expect("a runner commit")
}

#[test]
fn a_ci_fix_round_commit_says_ci() {
    let h = Harness::new();
    h.world().checks = [FAIL, FAIL, FAIL, FAIL, FAIL, PASS]
        .map(String::from)
        .into();
    let reviewer = FakeAgent::clean(Provider::Claude);
    let codex = FakeAgent::clean(Provider::Codex);
    assert_eq!(h.run_with_agents(Mode::Button, None, &reviewer, &codex), 0);
    assert!(codex.briefs.borrow()[0].starts_with("CI is failing on this PR."));
    let commit = runner_commit(&h);
    assert!(
        commit.contains("fix: CI failures, round 1 (Codex)"),
        "{commit}"
    );
}

#[test]
fn a_fix_now_commit_says_requested_fix() {
    let h = Harness::new();
    let reviewer = FakeAgent::clean(Provider::Claude);
    let codex = FakeAgent::clean(Provider::Codex);
    assert_eq!(
        h.run_with_agents(Mode::Fix, Some("- rename x"), &reviewer, &codex),
        0
    );
    let commit = runner_commit(&h);
    assert!(
        commit.contains("fix: requested fix, round 1 (Codex)"),
        "{commit}"
    );
}

#[test]
fn a_fixer_that_runs_git_merges_the_base_itself() {
    let h = Harness::new();
    h.world().mergeable = ["MERGEABLE", "CONFLICTING", "MERGEABLE"]
        .map(String::from)
        .into();
    let claude = FakeAgent::clean(Provider::Claude);
    // The fake Claude fixer commits nothing; only its brief and the absent runner merge matter.
    h.run_with_agents(Mode::Auto, None, &claude, &claude);
    assert!(claude.briefs.borrow()[0].contains("(git fetch origin main; a merge commit"));
    assert_eq!(h.called(" merge --no-edit"), 0);
}
