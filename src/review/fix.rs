//! Fix rounds of the review runner (docs/BEHAVIOR.md, A.2.3, `_fix_round`): one claude call
//! that edits and commits, then a push. Merging the base branch to clear conflicts and fixing
//! code (CI, review findings) have separate budgets: on a busy repo, merges alone must not use
//! up the rounds a finding needs.

use std::sync::OnceLock;

use regex::Regex;

use super::flow::{Flow, Run, Stop};
use crate::domain::provider::Provider;
use crate::ext::plain::{head, tail};

/// Code-fix rounds of one run: CI failures and blocking review findings.
pub const MAX_FIX_ROUNDS: u32 = 2;
/// Rounds of one run whose only job is merging the base branch to clear conflicts.
pub const MAX_MERGE_ROUNDS: u32 = 3;

/// What a fix round is for: it sets the round's budget and the subject of the commit the
/// runner makes for a fixer that cannot commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Round<'b> {
    /// Merge this base branch to clear conflicts.
    Merge(&'b str),
    /// Fix failing CI.
    Ci,
    /// Fix blocking review findings.
    Findings,
    /// A person's Fix now brief.
    Brief,
}

impl Round<'_> {
    fn budget(self) -> Budget {
        match self {
            Round::Merge(_) => Budget::Merge,
            Round::Ci | Round::Findings | Round::Brief => Budget::Code,
        }
    }

    /// The subject of the runner's commit for round `n` of the fixer `name`.
    fn subject(self, n: u32, name: &str) -> String {
        match self {
            Round::Merge(base) => {
                format!("merge: resolve conflicts with {base}, round {n} ({name})")
            }
            Round::Ci => format!("fix: CI failures, round {n} ({name})"),
            Round::Findings => format!("fix: review findings, round {n} ({name})"),
            Round::Brief => format!("fix: requested fix, round {n} ({name})"),
        }
    }
}

/// Which budget a fix round is taken from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Budget {
    /// Merge the base branch to clear conflicts (conflict brief only).
    Merge,
    /// Fix the code: CI failures, review findings, a person's brief.
    Code,
}

impl Budget {
    fn limit(self) -> u32 {
        match self {
            Budget::Merge => MAX_MERGE_ROUNDS,
            Budget::Code => MAX_FIX_ROUNDS,
        }
    }

    /// The block reason once this budget ran out.
    fn exhausted(self, remaining: &str) -> String {
        let (n, what) = match self {
            Budget::Merge => (
                MAX_MERGE_ROUNDS,
                "merge rounds (conflicts with the base branch)",
            ),
            Budget::Code => (MAX_FIX_ROUNDS, "code-fix rounds (CI and review findings)"),
        };
        format!("review: still not clean after {n} {what}:\n{remaining}")
    }
}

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

    /// A merge round: clear the conflicts with `base`. A fixer that cannot run git (its
    /// sandbox cannot write the worktree's git dir, and the runner commits for it) gets the
    /// merge started by the runner, conflicts left in the tree; any other fixer merges itself.
    pub(super) fn merge_round(&mut self, base: &str) -> Flow<()> {
        let runner_merges = self.t.fixer.runner_commits();
        let brief = if runner_merges {
            format!(
                "This PR conflicts with {base}. A merge of origin/{base} into this checkout is \
in progress, its conflicts are in the working tree. Resolve every conflict: edit the \
conflicted files and remove all conflict markers. Do not run git: the runner concludes the merge."
            )
        } else {
            format!(
                "This PR conflicts with {base}. Resolve the merge conflicts: merge \
origin/{base} into this checkout (git fetch origin {base}; a merge commit, never a rebase) \
and resolve them."
            )
        };
        let remaining = format!("merge conflicts with {base}");
        let merge_base = runner_merges.then_some(base);
        self.round(Round::Merge(base), &brief, &remaining, merge_base)
    }

    /// One fix round of kind `kind` for `brief`, taken from its budget; `remaining` is what
    /// is still wrong when that budget runs out. Rounds are numbered across both budgets.
    pub(super) fn fix_round(&mut self, kind: Round, brief: &str, remaining: &str) -> Flow<()> {
        self.round(kind, brief, remaining, None)
    }

    /// [`Self::fix_round`]; with `merge_base`, the runner first starts merging that base.
    fn round(
        &mut self,
        kind: Round,
        brief: &str,
        remaining: &str,
        merge_base: Option<&str>,
    ) -> Flow<()> {
        let budget = kind.budget();
        self.check_deadline()?;
        let used = match budget {
            Budget::Merge => self.merge_rounds,
            Budget::Code => self.rounds - self.merge_rounds,
        };
        if used >= budget.limit() {
            return Err(Stop::Block(budget.exhausted(remaining)));
        }
        self.rounds += 1;
        if budget == Budget::Merge {
            self.merge_rounds += 1;
            // The merge result was never reviewed: the next review is a full one (T-529).
            self.rereview = None;
        }
        let n = self.rounds;
        self.deps();
        let old = self.head_sha()?;
        if let Some(base) = merge_base {
            self.t.git.start_merge(self.wt(), base)?;
        }
        let fixer = self.t.fixer;
        let coauthor = match fixer.provider() {
            Provider::Claude => self.cfg.coauthor.as_str(),
            p => p.coauthor(),
        };
        let r = fixer.fix(self.wt(), brief, coauthor, &self.run_dir, n);
        let out = self.fix_result(fixer.provider(), r)?;
        let usage_kind = match budget {
            Budget::Merge => "merge",
            Budget::Code => "fix",
        };
        self.record_usage(usage_kind, n, &out, fixer);
        self.usage_limit_check(&out, fixer.provider())?;
        if fixer.runner_commits() {
            let msg = format!(
                "{}\n\nCo-Authored-By: {coauthor}",
                kind.subject(n, fixer.provider().name())
            );
            self.t.git.commit_all(self.wt(), &msg)?;
        }
        if self.head_sha()? == old {
            return Err(Stop::Block(no_commit_reason(n, out.result())));
        }
        if out.failed() {
            let why = head(out.result(), 300);
            return Err(Stop::Block(format!("review: fix round {n} failed: {why}")));
        }
        let subjects = self.t.git.subjects(self.wt(), &old)?;
        self.check_card()?;
        // Again: the fix may have changed the lockfile.
        self.deps();
        let (ok, msg) = self.t.git.push(self.wt(), &self.head);
        if ok {
            self.pushed_at = Some(self.t.clock.now());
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
