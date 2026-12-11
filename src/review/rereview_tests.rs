//! Review rounds after a fix round (T-529): the next review checks the fix only, unless a
//! merge round came in between.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::Path;

use crate::domain::provider::Provider;
use crate::ext::agent::{Agent, AgentError, AgentOut, ReviewReq};
use crate::ext::cmd::CmdOutput;
use crate::review::Mode;
use crate::review::testutil::*;

const BOOM: &str = "[important] a.rs:3 — boom";
const CANNOT_MERGE: &str = "Pull request bot/r#7 is not mergeable: the merge commit cannot be \
cleanly created.";

/// The prompts of the review calls, in order.
fn review_prompts(h: &Harness) -> Vec<String> {
    h.fake
        .specs()
        .iter()
        .filter(|s| s.program == "/fake/claude")
        .map(|s| {
            s.args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        })
        .filter(|a| a.contains(&"--json-schema".to_string()))
        .map(|a| a[1].clone())
        .collect()
}

fn runner_log(h: &Harness) -> String {
    std::fs::read_to_string(h.run_dir().join("runner.log")).unwrap()
}

#[test]
fn the_review_after_a_fix_round_checks_the_fix_only() {
    let h = Harness::new();
    h.world().reviews = [important(), CLEAN.to_string()].into();
    assert_eq!(h.run(Mode::Button), 0);
    let prompts = review_prompts(&h);
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[0], crate::review::core::review_prompt(URL, 7));
    assert!(prompts[1].starts_with(&format!("Re-review pull request {URL} after a fix")));
    assert!(prompts[1].contains(&format!("\n{BOOM}\n")));
    assert!(prompts[1].contains("`git diff sha1aaaaaaa..sha2bbbbbbb`"));
    assert!(prompts[1].contains("Do not re-review code that change did not touch"));
    let log = runner_log(&h);
    assert!(log.contains("review round 1: full review of PR #7"));
    assert!(
        log.contains(
            "review round 2: re-review of the fix, sha1aaa..sha2bbb, 1 finding to confirm"
        )
    );
    assert_eq!(h.moves()[0].1, "✅ merged #7 at sha2bbb");
}

#[test]
fn each_re_review_starts_from_the_round_before() {
    let h = Harness::new();
    h.world().reviews = [important(), important(), CLEAN.to_string()].into();
    assert_eq!(h.run(Mode::Button), 0);
    let prompts = review_prompts(&h);
    assert_eq!(prompts.len(), 3);
    assert!(prompts[1].contains("`git diff sha1aaaaaaa..sha2bbbbbbb`"));
    assert!(prompts[2].contains("`git diff sha2bbbbbbb..sha3bbbbbbb`"));
}

#[test]
fn a_ci_fix_after_the_findings_fix_is_part_of_the_same_range() {
    let h = Harness::new();
    h.world().reviews = [important(), CLEAN.to_string()].into();
    // Green for review 1, red after the findings fix, green after the CI fix.
    h.world().checks = [PASS, FAIL, FAIL, FAIL, FAIL, FAIL, PASS]
        .map(String::from)
        .into();
    assert_eq!(h.run(Mode::Button), 0);
    assert!(
        h.comments()
            .contains(&"🔧 fix round 2:\nfix: the thing".to_string())
    );
    let prompts = review_prompts(&h);
    assert_eq!(prompts.len(), 2);
    assert!(prompts[1].contains("`git diff sha1aaaaaaa..sha3bbbbbbb`"));
}

#[test]
fn after_a_merge_round_the_next_review_is_full() {
    let h = Harness::new();
    h.world().reviews = [important(), CLEAN.to_string(), CLEAN.to_string()].into();
    h.world().merge = [CmdOutput::fail(1, CANNOT_MERGE), CmdOutput::ok("merged")].into();
    assert_eq!(h.run(Mode::Button), 0);
    let prompts = review_prompts(&h);
    assert_eq!(prompts.len(), 3);
    assert!(prompts[1].starts_with("Re-review pull request"));
    assert_eq!(prompts[2], crate::review::core::review_prompt(URL, 7));
    assert!(runner_log(&h).contains("review round 3: full review of PR #7"));
}

#[test]
fn review_only_is_always_a_full_review() {
    let h = Harness::new();
    h.world().reviews = [important()].into();
    assert_eq!(h.run(Mode::ReviewOnly), 0);
    assert_eq!(
        review_prompts(&h),
        [crate::review::core::review_prompt(URL, 7)]
    );
}

/// A re-review's `(old, new, findings)`.
type Scope = (String, String, String);

/// A Codex that reviews from the diff text and records each review it was asked for: the
/// diff and the re-review's scope.
struct DiffReviewer {
    replies: RefCell<VecDeque<String>>,
    asked: RefCell<Vec<(String, Option<Scope>)>>,
}

fn reply(text: &str) -> AgentOut {
    AgentOut {
        value: serde_json::from_str(text).unwrap(),
        rc: Some(0),
        stderr: String::new(),
    }
}

impl Agent for DiffReviewer {
    fn provider(&self) -> Provider {
        Provider::Codex
    }

    fn review(&self, req: &ReviewReq) -> Result<AgentOut, AgentError> {
        let scope = req
            .rereview
            .map(|r| (r.old.to_string(), r.new.to_string(), r.findings.to_string()));
        self.asked.borrow_mut().push((req.diff.to_string(), scope));
        Ok(reply(&self.replies.borrow_mut().pop_front().unwrap()))
    }

    fn fix(&self, _: &Path, _: &str, _: &str, _: &Path, _: u32) -> Result<AgentOut, AgentError> {
        Ok(reply(r#"{"result":"fixed"}"#))
    }

    fn wants_diff(&self) -> bool {
        true
    }

    fn runner_commits(&self) -> bool {
        true
    }
}

#[test]
fn a_reviewer_given_the_diff_re_reviews_only_the_fix() {
    let h = Harness::new();
    h.world().status = " M a.rs\n".into();
    let codex = DiffReviewer {
        replies: RefCell::new([important(), CLEAN.to_string()].into()),
        asked: RefCell::default(),
    };
    assert_eq!(h.run_with_agents(Mode::Button, None, &codex, &codex), 0);
    let asked = codex.asked.borrow();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].1, None);
    let (old, new, findings) = asked[1].1.clone().expect("a re-review");
    assert_eq!(old, "sha1aaaaaaa");
    assert_eq!(new, h.world().local);
    assert_eq!(findings, BOOM);
    let range = format!("diff --no-color --no-ext-diff {old}..{new}");
    assert_eq!(h.called(&range), 1, "{:?}", h.calls());
    assert_eq!(h.called("diff --no-color --no-ext-diff origin/"), 1);
    assert!(runner_log(&h).contains("review round 2: re-review of the fix"));
}
