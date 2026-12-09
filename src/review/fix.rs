//! Fix rounds of the review runner (docs/BEHAVIOR.md, A.2.3, `_fix_round`): one claude call
//! that edits and commits, then a push.

use std::sync::OnceLock;

use regex::Regex;

use super::flow::{Flow, MAX_FIX_ROUNDS, Run, Stop};

const PUSH_OUTPUT_CHARS: usize = 1500;
const DEPS_OUTPUT_CHARS: usize = 600;
/// How much of the agent's result a "no commit" block carries: it ends with why.
const NO_COMMIT_REASON_CHARS: usize = 300;

/// git's own line for a ref refused because the branch moved. Matched on that line only: a
/// pre-push hook's output may say "rejected" too.
fn push_race() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?m)^\s*! \[rejected\]").expect("static regex"))
}

/// The end of `s`, marked with an ellipsis when cut: a pre-push hook prints its failing test
/// last.
pub(super) fn tail(s: &str, limit: usize) -> String {
    let s = s.trim();
    let count = s.chars().count();
    if count <= limit {
        return s.to_string();
    }
    let kept: String = s.chars().skip(count - limit).collect();
    format!("…{kept}")
}

/// The block line for a fix round that committed nothing, with the end of the agent's result
/// (it usually says why, e.g. there was nothing to fix); the bare line when it said nothing.
fn no_commit_reason(n: u32, result: &str) -> String {
    let why = tail(result, NO_COMMIT_REASON_CHARS);
    if why.is_empty() {
        format!("review: fix round {n} produced no commit")
    } else {
        format!("review: fix round {n} produced no commit: {why}")
    }
}

impl Run<'_> {
    /// Install the checkout's dependencies; a failure is noted, the push hook decides.
    pub(super) fn deps(&self) {
        if let Err(msg) = self.t.installer.ensure(self.t.git, self.wt()) {
            self.log(&format!("dependency install failed: {msg}"));
            self.say(&format!(
                "review: could not install dependencies, the push may fail: {}",
                tail(&msg, DEPS_OUTPUT_CHARS)
            ));
        }
    }

    /// One fix round for `brief`; `remaining` is what is still wrong when the rounds run out.
    pub(super) fn fix_round(&mut self, brief: &str, remaining: &str) -> Flow<()> {
        self.check_deadline()?;
        if self.rounds >= MAX_FIX_ROUNDS {
            return Err(Stop::Block(format!(
                "review: still not clean after {MAX_FIX_ROUNDS} fix rounds:\n{remaining}"
            )));
        }
        self.rounds += 1;
        let n = self.rounds;
        self.deps();
        let old = self.head_sha()?;
        let out = Self::claude_result(self.t.claude.fix(
            self.wt(),
            brief,
            &self.cfg.coauthor,
            &self.run_dir,
            n,
        ))?;
        self.usage_limit_check(&out)?;
        if self.head_sha()? == old {
            return Err(Stop::Block(no_commit_reason(n, out.result())));
        }
        if out.failed() {
            let why: String = out.result().chars().take(300).collect();
            return Err(Stop::Block(format!("review: fix round {n} failed: {why}")));
        }
        let subjects = self.t.git.subjects(self.wt(), &old)?;
        self.check_card()?;
        // Again: the fix may have changed the lockfile.
        self.deps();
        let (ok, msg) = self.t.git.push(self.wt(), &self.head);
        if ok {
            let mut lines = vec![format!("🔧 fix round {n}:")];
            lines.extend(subjects);
            self.say(&lines.join("\n"));
            return Ok(());
        }
        if !push_race().is_match(&msg) {
            return Err(Stop::Block(format!(
                "review: push failed: {}",
                tail(&msg, PUSH_OUTPUT_CHARS)
            )));
        }
        self.push_rejections += 1;
        if self.push_rejections > 1 {
            return Err(Stop::Block(format!(
                "review: push rejected twice: {}",
                tail(&msg, PUSH_OUTPUT_CHARS)
            )));
        }
        self.say("review: push rejected (someone pushed meanwhile); re-checking");
        self.refresh()
    }
}
