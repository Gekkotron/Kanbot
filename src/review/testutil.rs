//! Fakes for the review runner's tests: a board, a clock and a small "git and GitHub
//! world" behind a [`FakeCmd`]. Nothing here can start a real `gh`, `git` or `claude`.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tempfile::TempDir;

use super::Mode;
use super::board::Board;
use super::config::ReviewConfig;
use super::deps::Installer;
use super::flow::{Clock, Run, Tools};
use crate::ext::FakeCmd;
use crate::ext::agent::Agent;
use crate::ext::checkout::ReviewGit;
use crate::ext::claude::Claude;
use crate::ext::cmd::CmdOutput;
use crate::ext::gh::Gh;

pub const URL: &str = "https://github.com/bot/r/pull/7";
pub const CLEAN: &str = r#"{"structured_output":{"findings":[]}}"#;
pub const PASS: &str = r#"[{"name":"ci","state":"SUCCESS","bucket":"pass"}]"#;
pub const FAIL: &str = r#"[{"name":"ci","state":"FAILURE","bucket":"fail"}]"#;
pub const PENDING: &str = r#"[{"name":"ci","state":"PENDING","bucket":"pending"}]"#;

pub fn important() -> String {
    r#"{"structured_output":{"findings":[{"severity":"important","file":"a.rs","line":3,"summary":"boom"}]}}"#
        .to_string()
}

pub fn nit_only() -> String {
    r#"{"structured_output":{"findings":[{"severity":"nit","file":"a.rs","line":null,"summary":"style"}]}}"#
        .to_string()
}

/// The next scripted value; the last one repeats.
fn next<T: Clone>(q: &mut VecDeque<T>) -> T {
    if q.len() > 1 {
        q.pop_front().expect("non-empty")
    } else {
        q[0].clone()
    }
}

/// What GitHub and the checkout say, scripted per test.
pub struct World {
    pub local: String,
    pub remote: String,
    commits: u32,
    pub state: String,
    pub draft: bool,
    pub mergeable: VecDeque<String>,
    pub files: Vec<String>,
    pub changed: Option<i64>,
    pub checks: VecDeque<String>,
    pub reviews: VecDeque<String>,
    pub fix_out: VecDeque<CmdOutput>,
    pub fix_commits: bool,
    pub push: VecDeque<CmdOutput>,
    pub merge: VecDeque<CmdOutput>,
    /// What `git diff origin/<base>...HEAD` prints; `None`: a diff of its own per commit.
    pub diff: Option<String>,
    pub methods: String,
    pub checkout_fails: bool,
    /// What the failing `git fetch` prints.
    pub checkout_stderr: String,
    pub runs: String,
    pub review_timeout: bool,
    /// The PR head moves to this sha while claude reviews.
    pub review_moves_head: Option<String>,
    pub pr_view_fails: bool,
    /// What a failing `gh pr view` prints.
    pub pr_view_stderr: String,
    /// `gh pr view` fails with these first, one per call, then answers.
    pub pr_view_blips: VecDeque<String>,
    /// What `git remote get-url origin` prints in the project repo ("" = unknown).
    pub origin: String,
    /// `gh api repos/bot/r/actions/jobs/<id>` answers; an unknown id is a 404.
    pub jobs: HashMap<i64, Value>,
    /// What `git status --porcelain` prints: a runner-commit fixer's edits.
    pub status: String,
}

impl World {
    fn new() -> Self {
        World {
            local: "sha1aaaaaaa".into(),
            remote: "sha1aaaaaaa".into(),
            commits: 1,
            state: "OPEN".into(),
            draft: false,
            mergeable: VecDeque::from(["MERGEABLE".to_string()]),
            files: vec!["src/lib.rs".into()],
            changed: None,
            checks: VecDeque::from([PASS.to_string()]),
            reviews: VecDeque::from([CLEAN.to_string()]),
            fix_out: VecDeque::from([CmdOutput::ok(r#"{"result":"fixed"}"#)]),
            fix_commits: true,
            push: VecDeque::from([CmdOutput::ok("")]),
            merge: VecDeque::from([CmdOutput::ok("merged")]),
            diff: None,
            methods: r#"{"allow_merge_commit":true,"allow_squash_merge":true}"#.into(),
            checkout_fails: false,
            checkout_stderr: "fatal: couldn't find remote ref refs/heads/feat/x".into(),
            runs: "[]".into(),
            review_timeout: false,
            review_moves_head: None,
            pr_view_fails: false,
            pr_view_stderr: "GraphQL: Could not resolve to a PullRequest".into(),
            pr_view_blips: VecDeque::new(),
            origin: String::new(),
            jobs: HashMap::new(),
            status: " M a.rs\n".into(),
        }
    }

    /// Someone pushed to the PR branch.
    pub fn push_remote(&mut self, sha: &str) {
        self.remote = sha.into();
    }

    fn pr_json(&mut self) -> String {
        let files: Vec<Value> = self.files.iter().map(|p| json!({"path": p})).collect();
        json!({
            "number": 7, "state": self.state, "isDraft": self.draft,
            "headRefName": "feat/x", "headRefOid": self.remote, "baseRefName": "main",
            "mergeable": next(&mut self.mergeable), "url": URL, "files": files,
            "changedFiles": self.changed,
        })
        .to_string()
    }
}

pub struct FakeBoard {
    pub cards: Mutex<VecDeque<Value>>,
    pub project: Mutex<VecDeque<Value>>,
    pub comments: Mutex<Vec<String>>,
    /// `(to, comment, expected_from)` of each move asked for.
    pub moves: Mutex<Vec<(String, String, String)>>,
    pub move_result: Mutex<Result<bool, String>>,
}

pub fn card(status: &str) -> Value {
    json!({
        "id": "T-001", "status": status, "archived_at": null, "project_id": "proj",
        "agent": null, "links": [{"type": "pr", "value": URL}],
    })
}

pub fn project(auto_merge: bool) -> Value {
    json!({"id": "proj", "path": "/repo", "auto_merge": auto_merge})
}

impl FakeBoard {
    fn new() -> Self {
        FakeBoard {
            cards: Mutex::new(VecDeque::from([card("testing")])),
            project: Mutex::new(VecDeque::from([project(true)])),
            comments: Mutex::default(),
            moves: Mutex::default(),
            move_result: Mutex::new(Ok(true)),
        }
    }
}

impl Board for FakeBoard {
    fn task(&self, _id: &str) -> Result<Value, String> {
        Ok(next(&mut self.cards.lock().unwrap()))
    }

    fn project(&self, _id: &str) -> Result<Value, String> {
        Ok(next(&mut self.project.lock().unwrap()))
    }

    fn comment(&self, _id: &str, text: &str) {
        self.comments.lock().unwrap().push(text.to_string());
    }

    fn move_to(&self, _id: &str, to: &str, comment: &str, from: &str) -> Result<bool, String> {
        self.moves
            .lock()
            .unwrap()
            .push((to.into(), comment.into(), from.into()));
        self.move_result.lock().unwrap().clone()
    }
}

#[derive(Default)]
pub struct FakeClock {
    now: Cell<f64>,
    /// Every read of the clock moves it on by this much (a slow world).
    pub step: Cell<f64>,
    pub sleeps: Cell<u32>,
}

impl FakeClock {
    pub fn advance(&self, secs: f64) {
        self.now.set(self.now.get() + secs);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> f64 {
        let t = self.now.get();
        self.now.set(t + self.step.get());
        t
    }

    fn sleep(&self, secs: f64) {
        self.advance(secs);
        self.sleeps.set(self.sleeps.get() + 1);
    }
}

pub struct Harness {
    pub dir: TempDir,
    pub fake: Arc<FakeCmd>,
    pub world: Arc<Mutex<World>>,
    pub board: FakeBoard,
    pub clock: FakeClock,
    pub cfg: ReviewConfig,
    pub claude_bin: Option<PathBuf>,
}

impl Harness {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("run")).unwrap();
        let h = Harness {
            cfg: ReviewConfig::for_tests(dir.path()),
            dir,
            fake: Arc::new(FakeCmd::new()),
            world: Arc::new(Mutex::new(World::new())),
            board: FakeBoard::new(),
            clock: FakeClock::default(),
            claude_bin: Some(PathBuf::from("/fake/claude")),
        };
        h.install_world();
        h
    }

    pub fn run_dir(&self) -> PathBuf {
        self.dir.path().join("run")
    }

    fn wt(&self) -> String {
        self.run_dir().join("wt").to_string_lossy().into_owned()
    }

    pub fn world(&self) -> std::sync::MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }

    fn on(
        &self,
        prefix: &str,
        f: impl Fn(&mut World, &crate::ext::cmd::CmdSpec) -> CmdOutput + Send + Sync + 'static,
    ) {
        let w = Arc::clone(&self.world);
        self.fake
            .on_fn(prefix, move |spec| f(&mut w.lock().unwrap(), spec));
    }

    fn install_world(&self) {
        let wt = self.wt();
        self.fake
            .once("gh auth token -u bot", CmdOutput::ok("tok\n"));
        self.on("gh pr view", |w, _| {
            if w.pr_view_fails {
                return CmdOutput::fail(1, w.pr_view_stderr.clone());
            }
            if let Some(err) = w.pr_view_blips.pop_front() {
                return CmdOutput::fail(1, err);
            }
            CmdOutput::ok(w.pr_json())
        });
        self.on("gh pr checks", |w, _| CmdOutput::ok(next(&mut w.checks)));
        self.on("gh api repos/bot/r/actions/jobs/", |w, spec| {
            let line = spec.line();
            let id = line.rsplit('/').next().and_then(|t| t.parse::<i64>().ok());
            match id.and_then(|id| w.jobs.get(&id)) {
                Some(job) => CmdOutput::ok(job.to_string()),
                None => CmdOutput::fail(1, "HTTP 404"),
            }
        });
        self.on("gh api repos/", |w, _| CmdOutput::ok(w.methods.clone()));
        self.on("gh pr merge", |w, _| next(&mut w.merge));
        self.on("gh run list", |w, _| CmdOutput::ok(w.runs.clone()));
        self.fake.on("gh run", CmdOutput::ok(""));
        self.on("/fake/claude", |w, spec| {
            let is_review = spec.args.iter().any(|a| a == "--json-schema");
            if is_review {
                if w.review_timeout {
                    return CmdOutput {
                        timed_out: true,
                        ..Default::default()
                    };
                }
                if let Some(sha) = w.review_moves_head.take() {
                    w.remote = sha;
                }
                return CmdOutput::ok(next(&mut w.reviews));
            }
            if w.fix_commits {
                w.commits += 1;
                w.local = format!("sha{}bbbbbbb", w.commits);
            }
            next(&mut w.fix_out)
        });
        self.on(&format!("git -C {wt} rev-parse HEAD"), |w, _| {
            CmdOutput::ok(format!("{}\n", w.local))
        });
        self.on(&format!("git -C {wt} push"), |w, _| {
            let out = next(&mut w.push);
            if out.success() {
                w.remote = w.local.clone();
            }
            out
        });
        self.on(&format!("git -C {wt} diff"), |w, _| {
            let text = w.diff.clone().unwrap_or_else(|| {
                format!(
                    "diff --git a/a.rs b/a.rs\nindex 1..2\n@@ -1 +1 @@\n+{}\n",
                    w.local
                )
            });
            CmdOutput::ok(text)
        });
        self.on(&format!("git -C {wt} status"), |w, _| {
            CmdOutput::ok(w.status.clone())
        });
        self.on(&format!("git -C {wt} commit"), |w, _| {
            w.commits += 1;
            w.local = format!("sha{}bbbbbbb", w.commits);
            CmdOutput::ok("")
        });
        self.on(&format!("git -C {wt} checkout --detach"), |w, _| {
            w.local = w.remote.clone();
            CmdOutput::ok("")
        });
        self.fake.on(
            &format!("git -C {wt} log"),
            CmdOutput::ok("fix: the thing\n"),
        );
        self.on("git -C /repo fetch", |w, _| {
            if w.checkout_fails {
                CmdOutput::fail(128, w.checkout_stderr.clone())
            } else {
                CmdOutput::ok("")
            }
        });
        self.on("git -C /repo remote get-url origin", |w, _| {
            CmdOutput::ok(w.origin.clone())
        });
        self.fake.on("git -C", CmdOutput::ok(""));
    }

    /// Run the review to the end; the exit code.
    pub fn run(&self, mode: Mode) -> i32 {
        self.run_with_brief(mode, None)
    }

    /// [`run`](Self::run) with a fix brief.
    pub fn run_with_brief(&self, mode: Mode, brief: Option<&str>) -> i32 {
        let claude = Claude::new(&*self.fake, self.claude_bin.clone(), vec![], None);
        self.run_with_agents(mode, brief, &claude, &claude)
    }

    /// [`run_with_brief`](Self::run_with_brief) with the given reviewer and fixer.
    pub fn run_with_agents(
        &self,
        mode: Mode,
        brief: Option<&str>,
        reviewer: &dyn Agent,
        fixer: &dyn Agent,
    ) -> i32 {
        let gh = Gh::new(&*self.fake, "/usr/bin".into(), self.cfg.gh_user.clone())
            .with_net_pauses(vec![std::time::Duration::ZERO; 2]);
        gh.review_token().expect("token");
        let git = ReviewGit::new(&*self.fake, &self.run_dir(), vec![]);
        let installer = Installer::default();
        let tools = Tools {
            board: &self.board,
            gh: &gh,
            git: &git,
            reviewer,
            fixer,
            clock: &self.clock,
            installer: &installer,
        };
        Run::new(tools, &self.cfg, "T-001", mode, &self.run_dir())
            .with_brief(brief.map(String::from))
            .run()
    }

    pub fn comments(&self) -> Vec<String> {
        self.board.comments.lock().unwrap().clone()
    }

    pub fn moves(&self) -> Vec<(String, String, String)> {
        self.board.moves.lock().unwrap().clone()
    }

    pub fn calls(&self) -> Vec<String> {
        self.fake.calls()
    }

    pub fn called(&self, needle: &str) -> usize {
        self.calls().iter().filter(|c| c.contains(needle)).count()
    }

    pub fn set_card(&self, v: Value) {
        *self.board.cards.lock().unwrap() = VecDeque::from([v]);
    }

    pub fn script_projects(&self, v: Vec<Value>) {
        *self.board.project.lock().unwrap() = VecDeque::from(v);
    }

    pub fn script_cards(&self, v: Vec<Value>) {
        *self.board.cards.lock().unwrap() = VecDeque::from(v);
    }
}
