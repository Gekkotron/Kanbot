//! The review step with scripted reviewers and fixers (docs/BEHAVIOR.md, A.2.11).

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::Path;

use crate::domain::provider::{Fallback, Provider};
use crate::ext::agent::{Agent, AgentError, AgentOut, ReviewReq};
use crate::review::Mode;
use crate::review::flow::EXIT_RETRY_LATER;
use crate::review::testutil::*;

/// An agent that answers from a script and records what it was asked.
struct FakeAgent {
    provider: Provider,
    reviews: RefCell<VecDeque<Result<AgentOut, AgentError>>>,
    fixes: RefCell<VecDeque<Result<AgentOut, AgentError>>>,
    diffs: RefCell<Vec<String>>,
    briefs: RefCell<Vec<String>>,
    fix_calls: Cell<u32>,
}

fn out(text: &str) -> AgentOut {
    AgentOut {
        value: serde_json::from_str(text).unwrap(),
        rc: Some(0),
        stderr: String::new(),
    }
}

impl FakeAgent {
    fn new(provider: Provider, reviews: Vec<Result<AgentOut, AgentError>>) -> Self {
        FakeAgent {
            provider,
            reviews: RefCell::new(reviews.into()),
            fixes: RefCell::new(VecDeque::from([Ok(out(r#"{"result":"fixed"}"#))])),
            diffs: RefCell::default(),
            briefs: RefCell::default(),
            fix_calls: Cell::new(0),
        }
    }

    fn clean(provider: Provider) -> Self {
        Self::new(provider, vec![Ok(out(CLEAN))])
    }

    fn failing(provider: Provider, e: AgentError) -> Self {
        Self::new(provider, vec![Err(e)])
    }

    fn reviews_asked(&self) -> usize {
        self.diffs.borrow().len()
    }
}

impl Agent for FakeAgent {
    fn provider(&self) -> Provider {
        self.provider
    }

    fn review(&self, req: &ReviewReq) -> Result<AgentOut, AgentError> {
        self.diffs.borrow_mut().push(req.diff.to_string());
        let mut q = self.reviews.borrow_mut();
        if q.len() > 1 {
            q.pop_front().unwrap()
        } else {
            q[0].clone()
        }
    }

    fn fix(
        &self,
        _wt: &Path,
        brief: &str,
        _coauthor: &str,
        _run_dir: &Path,
        _n: u32,
    ) -> Result<AgentOut, AgentError> {
        self.briefs.borrow_mut().push(brief.to_string());
        self.fix_calls.set(self.fix_calls.get() + 1);
        self.fixes.borrow()[0].clone()
    }

    fn wants_diff(&self) -> bool {
        !matches!(self.provider, Provider::Claude)
    }

    fn runner_commits(&self) -> bool {
        !matches!(self.provider, Provider::Claude)
    }
}

fn blocked(h: &Harness, reason: &str) {
    assert_eq!(
        h.moves(),
        [(
            "blocked".to_string(),
            reason.to_string(),
            "testing".to_string()
        )]
    );
}

const STOPPED: &str = "review: Groq could not review: slow down. Pick another reviewer in the Review & merge menu to review it now.";

#[test]
fn a_clean_groq_review_merges_as_usual_and_gets_the_diff() {
    let h = Harness::new();
    let groq = FakeAgent::clean(Provider::Groq);
    let fixer = FakeAgent::clean(Provider::Claude);
    assert_eq!(h.run_with_agents(Mode::Auto, None, &groq, &fixer), 0);
    assert_eq!(h.comments(), ["🔍 review round 1: clean"]);
    assert_eq!(h.moves()[0].0, "done");
    let diffs = groq.diffs.borrow();
    assert_eq!(diffs.len(), 1);
    assert!(
        diffs[0].contains("@@ -1 +1 @@"),
        "hunks are kept: {diffs:?}"
    );
    assert_eq!(fixer.reviews_asked(), 0);
}

#[test]
fn an_agent_that_does_not_want_the_diff_does_not_fetch_it() {
    let h = Harness::new();
    let claude = FakeAgent::clean(Provider::Claude);
    assert_eq!(h.run_with_agents(Mode::Auto, None, &claude, &claude), 0);
    assert_eq!(claude.diffs.borrow()[0], "");
    assert_eq!(h.called("diff --no-color"), 0);
}

#[test]
fn a_limit_with_the_stop_fallback_blocks_and_never_calls_the_fixer() {
    let h = Harness::new();
    let groq = FakeAgent::failing(Provider::Groq, AgentError::Limited("slow down".into()));
    let fixer = FakeAgent::clean(Provider::Claude);
    assert_eq!(h.run_with_agents(Mode::Auto, None, &groq, &fixer), 0);
    blocked(&h, STOPPED);
    assert_eq!(fixer.reviews_asked() + fixer.fix_calls.get() as usize, 0);
}

#[test]
fn a_diff_that_is_too_large_is_handled_like_a_limit() {
    let h = Harness::new();
    let groq = FakeAgent::failing(Provider::Groq, AgentError::TooLarge("slow down".into()));
    let fixer = FakeAgent::clean(Provider::Claude);
    assert_eq!(h.run_with_agents(Mode::Auto, None, &groq, &fixer), 0);
    blocked(&h, STOPPED);
}

#[test]
fn a_cli_reviewer_whose_failed_output_says_limit_counts_as_limited() {
    let h = Harness::new();
    let failed = AgentOut {
        value: serde_json::json!({"is_error": true, "result": "usage limit reached, try later"}),
        rc: Some(1),
        stderr: String::new(),
    };
    let codex = FakeAgent::new(Provider::Codex, vec![Ok(failed)]);
    let fixer = FakeAgent::clean(Provider::Claude);
    assert_eq!(h.run_with_agents(Mode::Auto, None, &codex, &fixer), 0);
    assert!(
        h.moves()[0]
            .1
            .starts_with("review: Codex could not review: ")
    );
}

#[test]
fn a_limit_with_the_fixer_fallback_reviews_with_the_fixer() {
    let mut h = Harness::new();
    h.cfg.fallback = Fallback::Fixer;
    let groq = FakeAgent::failing(Provider::Groq, AgentError::Limited("slow down".into()));
    let fixer = FakeAgent::clean(Provider::Claude);
    assert_eq!(h.run_with_agents(Mode::Auto, None, &groq, &fixer), 0);
    assert_eq!(
        h.comments(),
        [
            "review: Groq could not review (slow down); reviewing with Claude instead",
            "🔍 review round 1: clean"
        ]
    );
    assert_eq!(h.moves()[0].0, "done");
    assert_eq!(fixer.reviews_asked(), 1);
}

#[test]
fn a_fixer_fallback_that_hits_the_claude_limit_retries_later() {
    let mut h = Harness::new();
    h.cfg.fallback = Fallback::Fixer;
    let groq = FakeAgent::failing(Provider::Groq, AgentError::Limited("slow down".into()));
    let limited = AgentOut {
        value: serde_json::json!({"is_error": true, "result": "You've hit your limit"}),
        rc: Some(1),
        stderr: String::new(),
    };
    let fixer = FakeAgent::new(Provider::Claude, vec![Ok(limited)]);
    assert_eq!(
        h.run_with_agents(Mode::Auto, None, &groq, &fixer),
        EXIT_RETRY_LATER
    );
    assert_eq!(
        h.comments().last().unwrap(),
        "review: Claude usage limit reached, click Review & merge to retry"
    );
}

#[test]
fn the_fixer_fallback_never_loops_on_the_same_provider() {
    let mut h = Harness::new();
    h.cfg.fallback = Fallback::Fixer;
    let codex = FakeAgent::failing(Provider::Codex, AgentError::Limited("quota".into()));
    let fixer = FakeAgent::clean(Provider::Codex);
    assert_eq!(h.run_with_agents(Mode::Auto, None, &codex, &fixer), 0);
    blocked(
        &h,
        "review: Codex could not review: quota. Pick another reviewer in the Review & merge menu to review it now.",
    );
    assert_eq!(fixer.reviews_asked(), 0);
}

#[test]
fn a_fallback_reviewer_that_is_limited_too_stops_with_its_own_name() {
    let mut h = Harness::new();
    h.cfg.fallback = Fallback::Fixer;
    let groq = FakeAgent::failing(Provider::Groq, AgentError::Limited("slow down".into()));
    let fixer = FakeAgent::failing(Provider::Gemini, AgentError::Limited("quota".into()));
    assert_eq!(h.run_with_agents(Mode::Auto, None, &groq, &fixer), 0);
    assert_eq!(
        h.moves()[0].1,
        "review: Gemini could not review: quota. Pick another reviewer in the Review & merge menu to review it now."
    );
}

#[test]
fn a_rejected_request_blocks_with_the_reason() {
    let h = Harness::new();
    let groq = FakeAgent::failing(Provider::Groq, AgentError::Rejected("bad key".into()));
    let fixer = FakeAgent::clean(Provider::Claude);
    assert_eq!(h.run_with_agents(Mode::Auto, None, &groq, &fixer), 0);
    blocked(&h, "review: Groq rejected the request: bad key");
}

#[test]
fn the_cli_failures_name_the_provider() {
    for (e, text) in [
        (AgentError::Unavailable, "review: codex CLI not found"),
        (AgentError::Timeout, "review: codex timed out"),
    ] {
        let h = Harness::new();
        let codex = FakeAgent::failing(Provider::Codex, e);
        let fixer = FakeAgent::clean(Provider::Claude);
        assert_eq!(h.run_with_agents(Mode::Auto, None, &codex, &fixer), 0);
        blocked(&h, text);
    }
}

#[test]
fn a_network_failure_is_the_network_block() {
    let h = Harness::new();
    let groq = FakeAgent::failing(
        Provider::Groq,
        AgentError::Network("dial tcp: lookup api.groq.com: no such host".into()),
    );
    let fixer = FakeAgent::clean(Provider::Claude);
    assert_eq!(h.run_with_agents(Mode::Auto, None, &groq, &fixer), 0);
    blocked(
        &h,
        "review: network error: dial tcp: lookup api.groq.com: no such host",
    );
}

#[test]
fn any_network_failure_of_an_agent_is_the_network_block() {
    // Whatever curl said: the A.2.8 retry must bring the card back, never a crash.
    let h = Harness::new();
    let groq = FakeAgent::failing(
        Provider::Groq,
        AgentError::Network("Groq: curl failed".into()),
    );
    let fixer = FakeAgent::clean(Provider::Claude);
    assert_eq!(h.run_with_agents(Mode::Auto, None, &groq, &fixer), 0);
    blocked(&h, "review: network error: Groq: curl failed");
}

#[test]
fn review_only_comments_a_limit_and_leaves_the_card() {
    let h = Harness::new();
    let groq = FakeAgent::failing(Provider::Groq, AgentError::Limited("slow down".into()));
    let fixer = FakeAgent::clean(Provider::Claude);
    assert_eq!(h.run_with_agents(Mode::ReviewOnly, None, &groq, &fixer), 0);
    assert_eq!(h.comments(), [STOPPED]);
    assert!(h.moves().is_empty());
    assert_eq!(fixer.fix_calls.get(), 0);
}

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
    let (add, commit, push) = (pos("add -A"), pos(" commit -m "), pos(" push origin"));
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
        pos(" push origin"),
    );
    assert!(
        fetch < merge && merge < commit && commit < push,
        "{calls:?}"
    );
    assert!(!h.world().merging, "the runner concluded the merge");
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

#[test]
fn a_fixer_that_hits_its_limit_retries_later_with_its_name() {
    let h = Harness::new();
    let reviewer = FakeAgent::new(Provider::Claude, vec![Ok(out(&important()))]);
    let codex = FakeAgent::clean(Provider::Codex);
    codex
        .fixes
        .replace(VecDeque::from([Err(AgentError::Limited("quota".into()))]));
    assert_eq!(
        h.run_with_agents(Mode::Auto, None, &reviewer, &codex),
        EXIT_RETRY_LATER
    );
    assert_eq!(
        h.comments().last().unwrap(),
        "review: Codex usage limit reached, click Review & merge to retry"
    );
}
