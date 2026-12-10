//! The world outside the board for the lifecycle scenario: super.engineering (worktrees and
//! one worker agent), GitHub (one PR and its CI), git and claude, answered from shared state
//! behind a [`FakeCmd`]. Nothing here can start a real process.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};

use crate::ext::FakeCmd;
use crate::ext::cmd::{CmdOutput, CmdSpec};

pub const SE: &str = "/fake/bin/se";
pub const CLAUDE: &str = "/fake/claude";
pub const PR_URL: &str = "https://github.com/bot/demo/pull/7";
pub const SE_PROJECT: &str = "se-demo";
/// The id super.engineering gives the worker's worktree item.
pub const ITEM_ID: &str = "wt-item-1";
/// What `se worktree delete` says for a branch that was pushed without `-u`.
pub const NO_UPSTREAM: &str = "worktree has a branch with no upstream (push state unverifiable)";

/// The worker's agent as super.engineering lists it.
#[derive(Debug, Clone)]
pub struct Agent {
    pub id: String,
    pub label: String,
    /// `working` or `idle`.
    pub state: String,
    /// Its last message.
    pub text: String,
}

/// The card's pull request on GitHub.
#[derive(Debug, Clone)]
pub struct Pr {
    /// `OPEN` or `MERGED`.
    pub state: String,
    pub head: String,
    pub ci_green: bool,
}

#[derive(Debug, Default)]
pub struct World {
    /// The project's primary checkout.
    pub repo: String,
    /// Where super.engineering creates worktrees.
    pub wt_root: PathBuf,
    /// The worker's worktree (path, name), once created.
    pub worktree: Option<(String, String)>,
    /// `None`: super.engineering does not list the agent (restarted, tab not open).
    pub agent: Option<Agent>,
    /// The commit checked out in the worktree.
    pub head: String,
    pub pr: Option<Pr>,
    /// Every `se worktree create` worktree name.
    pub creates: Vec<String>,
    /// Every prompt given to a new agent (`se layout run tabs`).
    pub launches: Vec<String>,
    /// Every prompt sent to the agent (`se agent send`).
    pub sent: Vec<String>,
    /// `se worktree delete` without `--force` is refused for a missing upstream.
    pub refuse_plain_delete: bool,
    pub deleted: bool,
    pub merges: u32,
    agents_made: u32,
}

impl World {
    /// A worktree that `se worktree delete` removed is no longer listed.
    fn worktree_item(&self) -> Option<Value> {
        let (path, name) = self.worktree.as_ref().filter(|_| !self.deleted)?;
        let pr = self
            .pr
            .as_ref()
            .map(|p| json!({"state": p.state, "url": PR_URL}));
        Some(json!({
            "id": ITEM_ID, "project_id": SE_PROJECT, "path": path, "worktree": name,
            "branch": name, "local": {"uncommitted": 0, "unpushed": 0}, "pr": pr,
        }))
    }

    fn workspace_list(&self) -> Value {
        let mut items = vec![json!({
            "id": "primary-1", "project_id": SE_PROJECT, "path": self.repo, "is_primary": true,
        })];
        items.extend(self.worktree_item());
        json!({"response": {"workspaces": [{"id": "ws-1", "sections": [{"projects": [
            {"project_id": SE_PROJECT, "blank_worktree_creation": "available", "items": items},
        ]}]}]}})
    }

    fn create(&mut self, name: &str) -> Value {
        let path = self.wt_root.join(name);
        std::fs::create_dir_all(&path).expect("worktree dir");
        let path = path.to_string_lossy().into_owned();
        self.creates.push(name.to_string());
        self.worktree = Some((path.clone(), name.to_string()));
        json!({"path": path})
    }

    fn launch(&mut self, label: &str, prompt: &str) -> Value {
        self.agents_made += 1;
        let id = format!("agent-{}", self.agents_made);
        self.launches.push(prompt.to_string());
        self.agent = Some(Agent {
            id: id.clone(),
            label: label.to_string(),
            state: "working".into(),
            text: String::new(),
        });
        json!({"stable_target_id": id})
    }

    /// The listed agent, when `worktree` is the worker's.
    fn agent_in(&self, worktree: &str) -> Option<&Agent> {
        let (path, _) = self.worktree.as_ref()?;
        (path == worktree).then_some(self.agent.as_ref()).flatten()
    }

    fn pr_json(&self) -> Value {
        let Some(pr) = &self.pr else {
            return Value::Null;
        };
        let rollup = if pr.ci_green {
            json!([{"name": "ci", "status": "COMPLETED", "conclusion": "SUCCESS"}])
        } else {
            json!([{"name": "ci", "status": "IN_PROGRESS", "conclusion": ""}])
        };
        json!({
            "number": 7, "state": pr.state, "isDraft": false, "headRefName": "kb-branch",
            "headRefOid": pr.head, "baseRefName": "main", "mergeable": "MERGEABLE",
            "url": PR_URL, "files": [{"path": "src/lib.rs"}], "changedFiles": 1,
            "statusCheckRollup": rollup,
        })
    }

    fn checks(&self) -> Value {
        match &self.pr {
            Some(p) if p.ci_green => json!([{"name": "ci", "state": "SUCCESS", "bucket": "pass"}]),
            Some(_) => json!([{"name": "ci", "state": "PENDING", "bucket": "pending"}]),
            None => json!([]),
        }
    }

    /// `gh pr merge <url> --merge --match-head-commit <sha>`: only a green PR at that head.
    fn merge(&mut self, spec: &CmdSpec) -> CmdOutput {
        let sha = arg_after(spec, "--match-head-commit").unwrap_or_default();
        match &mut self.pr {
            Some(pr) if pr.ci_green && pr.state == "OPEN" && pr.head == sha => {
                pr.state = "MERGED".into();
                self.merges += 1;
                CmdOutput::ok("merged")
            }
            _ => CmdOutput::fail(1, "GraphQL: Pull request is not mergeable"),
        }
    }
}

/// The value after `flag` in a command's arguments.
pub fn arg_after(spec: &CmdSpec, flag: &str) -> Option<String> {
    let args: Vec<String> = spec
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let i = args.iter().position(|a| a == flag)?;
    args.get(i + 1).cloned()
}

fn ok_json(v: &Value) -> CmdOutput {
    CmdOutput::ok(v.to_string())
}

/// How `se` answers for an agent it does not know.
fn not_found() -> CmdOutput {
    CmdOutput {
        stdout: r#"{"error":{"code":"not_found","message":"no such agent"}}"#.into(),
        ..CmdOutput::fail(1, "")
    }
}

pub type Shared = Arc<Mutex<World>>;

pub fn lock(w: &Shared) -> MutexGuard<'_, World> {
    w.lock().unwrap_or_else(|e| e.into_inner())
}

/// Answer every command the board, the autopilot and the review runner run from `world`.
/// Rules are tried in order, so the specific ones come first.
pub fn install(fake: &FakeCmd, world: &Shared) {
    let on = |prefix: &str, f: fn(&mut World, &CmdSpec) -> CmdOutput| {
        let w = Arc::clone(world);
        fake.on_fn(prefix, move |spec| f(&mut lock(&w), spec));
    };
    on(&format!("{SE} workspace list"), |w, _| {
        ok_json(&w.workspace_list())
    });
    on(&format!("{SE} worktree create"), |w, spec| {
        let name = arg_after(spec, "--worktree-name").unwrap_or_default();
        ok_json(&w.create(&name))
    });
    on(&format!("{SE} layout run tabs"), |w, spec| {
        let label = arg_after(spec, "--label").unwrap_or_default();
        let prompt = arg_after(spec, "--prompt").unwrap_or_default();
        ok_json(&w.launch(&label, &prompt))
    });
    on(&format!("{SE} agents list"), |w, spec| {
        let wt = arg_after(spec, "--worktree").unwrap_or_default();
        let agents: Vec<Value> = w
            .agent_in(&wt)
            .map(|a| {
                json!({"state": a.state, "provider_key": "claude",
                    "stable_target_id": a.id, "label": a.label})
            })
            .into_iter()
            .collect();
        ok_json(&json!({"response": {"agents": agents}}))
    });
    on(&format!("{SE} agent read"), |w, spec| {
        let wt = arg_after(spec, "--worktree").unwrap_or_default();
        match w.agent_in(&wt) {
            Some(a) => {
                ok_json(&json!({"response": {"targets": [{"messages": [{"text": a.text}]}]}}))
            }
            None => not_found(),
        }
    });
    on(&format!("{SE} agent send"), |w, spec| {
        let prompt = arg_after(spec, "--prompt").unwrap_or_default();
        let Some(agent) = w.agent.as_mut() else {
            return not_found();
        };
        agent.state = "working".into();
        agent.text = String::new();
        w.sent.push(prompt);
        ok_json(&json!({"ok": true}))
    });
    on(
        &format!("{SE} worktree delete {ITEM_ID} --force"),
        |w, _| delete(w),
    );
    on(&format!("{SE} worktree delete {ITEM_ID}"), |w, _| {
        if w.refuse_plain_delete {
            CmdOutput::fail(2, NO_UPSTREAM)
        } else {
            delete(w)
        }
    });
    on(&format!("{SE} worktree close"), |_, _| ok_json(&json!({})));
    fake.on("gh auth token", CmdOutput::ok("tok\n"));
    on("gh pr list --head", |w, _| match &w.pr {
        Some(_) => ok_json(&json!([{"url": PR_URL}])),
        None => ok_json(&json!([])),
    });
    on("gh pr view", |w, _| ok_json(&w.pr_json()));
    on("gh pr checks", |w, _| ok_json(&w.checks()));
    on("gh pr merge", World::merge);
    on("gh api repos/", |_, _| {
        ok_json(&json!({"allow_merge_commit": true, "allow_squash_merge": true}))
    });
    fake.on("gh run list", CmdOutput::ok("[]"));
    on(CLAUDE, |_, spec| {
        if spec.args.iter().any(|a| a == "--json-schema") {
            CmdOutput::ok(r#"{"structured_output":{"findings":[]}}"#)
        } else {
            CmdOutput::fail(1, "the scenario expects no fix round")
        }
    });
    on("git -C", git);
    fake.on("osascript", CmdOutput::ok(""));
}

fn delete(w: &mut World) -> CmdOutput {
    if let Some((path, _)) = &w.worktree {
        let _ = std::fs::remove_dir_all(path);
    }
    w.deleted = true;
    ok_json(&json!({}))
}

/// `git -C <dir> ...`: the worktree's branch and HEAD, the repo's origin; anything else
/// (fetch, worktree add, remove) succeeds.
fn git(w: &mut World, spec: &CmdSpec) -> CmdOutput {
    let args: Vec<String> = spec
        .args
        .iter()
        .skip(2)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["rev-parse", "--abbrev-ref", "HEAD"] => match &w.worktree {
            Some((_, name)) => CmdOutput::ok(format!("{name}\n")),
            None => CmdOutput::fail(128, "not a git repository"),
        },
        ["rev-parse", "HEAD"] => CmdOutput::ok(format!("{}\n", w.head)),
        ["remote", "get-url", "origin"] => CmdOutput::ok("https://github.com/bot/demo.git\n"),
        ["symbolic-ref", ..] => CmdOutput::ok("origin/main\n"),
        _ => CmdOutput::ok(""),
    }
}

/// A shared world whose worktrees go under `root`.
pub fn new_world(root: &Path, repo: &str) -> Shared {
    Arc::new(Mutex::new(World {
        repo: repo.to_string(),
        wt_root: root.join("worktrees"),
        head: "a1b2c3d4e5f60718".into(),
        ..Default::default()
    }))
}
