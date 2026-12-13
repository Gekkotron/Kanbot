//! The world outside the board for the Orca scenario: Orca (one repo, its worktrees and one
//! chat agent, answering like the `orca … --json` CLI of `src/ext/testdata/orca`), an idle
//! super.engineering for the projects still on it, GitHub (one PR) and git, behind a
//! [`FakeCmd`]. Nothing here can start a real process.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};

use super::world::arg_after;
use crate::ext::FakeCmd;
use crate::ext::cmd::{CmdOutput, CmdSpec};

pub const ORCA: &str = "/fake/bin/orca";
pub const SE: &str = "/fake/bin/se";
pub const REPO_ID: &str = "repo-demo";
pub const PR_URL: &str = "https://github.com/bot/demo/pull/9";

/// The worker's chat agent as Orca lists it.
#[derive(Debug, Clone)]
pub struct Agent {
    pub id: String,
    pub title: String,
    /// Orca's state: `working` or `done` (its turn ended).
    pub state: String,
    pub text: String,
}

#[derive(Debug, Default)]
pub struct World {
    pub repo: String,
    pub wt_root: PathBuf,
    /// The worker's worktree (path, name), once created.
    pub worktree: Option<(String, String)>,
    pub agent: Option<Agent>,
    /// The commit checked out in the worktree.
    pub head: String,
    /// The PR's state (`OPEN`, `MERGED`) and head commit.
    pub pr: Option<(String, String)>,
    /// Orca does not answer (`orca status` says the runtime is not running).
    pub down: bool,
    pub creates: Vec<String>,
    pub launches: Vec<String>,
    pub sent: Vec<String>,
    pub removed: Vec<String>,
}

impl World {
    fn item_id(path: &str) -> String {
        format!("{REPO_ID}::{path}")
    }

    fn worktrees(&self) -> Value {
        let mut rows = vec![json!({
            "id": Self::item_id(&self.repo), "repoId": REPO_ID, "path": self.repo,
            "branch": "refs/heads/main", "isBare": false, "isMainWorktree": true,
            "displayName": "demo",
        })];
        if let Some((path, name)) = &self.worktree {
            rows.push(json!({
                "id": Self::item_id(path), "repoId": REPO_ID, "path": path,
                "branch": format!("refs/heads/{name}"), "isBare": false,
                "isMainWorktree": false, "displayName": name,
            }));
        }
        json!({"worktrees": rows, "totalCount": rows.len(), "truncated": false})
    }

    fn create(&mut self, name: &str) -> Value {
        let path = self.wt_root.join(name);
        std::fs::create_dir_all(&path).expect("worktree dir");
        let path = path.to_string_lossy().into_owned();
        self.creates.push(name.to_string());
        self.worktree = Some((path.clone(), name.to_string()));
        json!({"worktree": {"id": Self::item_id(&path), "repoId": REPO_ID, "path": path,
            "branch": format!("refs/heads/{name}"), "displayName": name}})
    }

    /// `path:<worktree>` names the worker's worktree.
    fn is_worktree(&self, selector: &str) -> bool {
        let path = selector.strip_prefix("path:").unwrap_or(selector);
        self.worktree.as_ref().is_some_and(|(p, _)| p == path)
    }

    fn launch(&mut self, spec: &CmdSpec) -> CmdOutput {
        let sel = arg_after(spec, "--worktree").unwrap_or_default();
        if !self.is_worktree(&sel) {
            return orca_error("selector_not_found", "no such worktree");
        }
        let prompt = arg_after(spec, "--prompt").unwrap_or_default();
        let id = format!("chat-{}", self.launches.len() + 1);
        self.launches.push(prompt);
        self.agent = Some(Agent {
            id: id.clone(),
            title: "Claude".into(),
            state: "working".into(),
            text: String::new(),
        });
        let path = self.worktree.as_ref().map(|(p, _)| p.clone()).unwrap();
        orca_ok(json!({
            "outcome": {"kind": "structured", "sessionId": id},
            "worktreeId": Self::item_id(&path),
        }))
    }

    fn agent_list(&self, spec: &CmdSpec) -> CmdOutput {
        let sel = arg_after(spec, "--worktree").unwrap_or_default();
        if !self.is_worktree(&sel) {
            return orca_error("selector_not_found", "no such worktree");
        }
        let agents: Vec<Value> = self
            .agent
            .iter()
            .map(|a| {
                json!({"orcaSessionId": a.id, "kind": "chat", "agent": "claude",
                    "state": a.state, "title": a.title})
            })
            .collect();
        orca_ok(json!({"agents": agents, "truncated": false}))
    }

    fn agent_read(&self, spec: &CmdSpec) -> CmdOutput {
        let id = arg_after(spec, "--id").unwrap_or_default();
        match self.agent.as_ref().filter(|a| a.id == id) {
            Some(a) => orca_ok(json!({"entries": [
                {"kind": "message", "role": "assistant", "text": a.text},
            ]})),
            None => orca_error("agent_unknown", "no such agent"),
        }
    }

    fn agent_send(&mut self, spec: &CmdSpec) -> CmdOutput {
        let id = arg_after(spec, "--id").unwrap_or_default();
        let text = arg_after(spec, "--text").unwrap_or_default();
        let Some(agent) = self.agent.as_mut().filter(|a| a.id == id) else {
            return orca_error("agent_unknown", "no such agent");
        };
        agent.state = "working".into();
        agent.text = String::new();
        self.sent.push(text);
        orca_ok(json!({"status": "accepted"}))
    }

    fn remove(&mut self, spec: &CmdSpec) -> CmdOutput {
        let sel = arg_after(spec, "--worktree").unwrap_or_default();
        let id = sel.strip_prefix("id:").unwrap_or(&sel).to_string();
        let Some((path, _)) = self.worktree.clone() else {
            return orca_error("selector_not_found", "no such worktree");
        };
        if id != Self::item_id(&path) {
            return orca_error("selector_not_found", "no such worktree");
        }
        let _ = std::fs::remove_dir_all(&path);
        self.worktree = None;
        self.agent = None;
        self.removed.push(id);
        orca_ok(json!({"removed": true}))
    }

    fn status(&self) -> CmdOutput {
        let (state, reachable) = if self.down {
            ("not_running", false)
        } else {
            ("ready", true)
        };
        orca_ok(json!({"runtime": {"state": state, "reachable": reachable}}))
    }
}

fn orca_ok(result: Value) -> CmdOutput {
    CmdOutput::ok(json!({"ok": true, "result": result}).to_string())
}

fn orca_error(code: &str, message: &str) -> CmdOutput {
    CmdOutput {
        stdout: json!({"ok": false, "error": {"code": code, "message": message}}).to_string(),
        ..CmdOutput::fail(1, "")
    }
}

pub type Shared = Arc<Mutex<World>>;

pub fn lock(w: &Shared) -> MutexGuard<'_, World> {
    w.lock().unwrap_or_else(|e| e.into_inner())
}

/// Answer every command the autopilot runs from `world`; rules are tried in order.
pub fn install(fake: &FakeCmd, world: &Shared) {
    let on = |prefix: &str, f: fn(&mut World, &CmdSpec) -> CmdOutput| {
        let w = Arc::clone(world);
        fake.on_fn(prefix, move |spec| {
            let mut w = lock(&w);
            let orca = spec.program.to_string_lossy() == ORCA;
            if w.down && orca && spec.args.first().is_some_and(|a| a != "status") {
                return orca_error("runtime_unavailable", "Orca is not running");
            }
            f(&mut w, spec)
        });
    };
    on(&format!("{ORCA} status"), |w, _| w.status());
    on(&format!("{ORCA} repo list"), |w, _| {
        orca_ok(json!({"repos": [{"id": REPO_ID, "path": w.repo, "kind": "git"}]}))
    });
    on(&format!("{ORCA} worktree list"), |w, _| {
        orca_ok(w.worktrees())
    });
    on(&format!("{ORCA} worktree create"), |w, spec| {
        let name = arg_after(spec, "--name").unwrap_or_default();
        orca_ok(w.create(&name))
    });
    on(&format!("{ORCA} worktree rm"), World::remove);
    on(&format!("{ORCA} agent launch"), World::launch);
    on(&format!("{ORCA} agent list"), |w, spec| w.agent_list(spec));
    on(&format!("{ORCA} agent read"), |w, spec| w.agent_read(spec));
    on(&format!("{ORCA} agent send"), World::agent_send);
    on(&format!("{ORCA} terminal close"), |_, _| {
        orca_ok(json!({"closed": 0}))
    });
    // super.engineering holds none of the scenario's projects, and answers.
    fake.on(
        &format!("{SE} workspace list"),
        CmdOutput::ok(r#"{"response":{"workspaces":[]}}"#),
    );
    fake.on(
        &format!("{SE} agents list"),
        CmdOutput::ok(r#"{"response":{"agents":[]}}"#),
    );
    fake.on("gh auth token", CmdOutput::ok("tok\n"));
    on("gh pr list --head", |w, _| match &w.pr {
        Some(_) => CmdOutput::ok(json!([{"url": PR_URL}]).to_string()),
        None => CmdOutput::ok("[]"),
    });
    on("gh pr view", |w, _| match &w.pr {
        Some((state, head)) => CmdOutput::ok(
            json!({"number": 9, "state": state, "isDraft": false, "headRefName": "kb",
                "headRefOid": head, "baseRefName": "main", "url": PR_URL,
                "statusCheckRollup": []})
            .to_string(),
        ),
        None => CmdOutput::fail(1, "no pull requests found"),
    });
    fake.on("gh pr checks", CmdOutput::ok("[]"));
    fake.on("gh run list", CmdOutput::ok("[]"));
    on("git -C", git);
    fake.on("osascript", CmdOutput::ok(""));
}

/// `git -C <dir> ...`: the worktree's branch, HEAD and clean status; anything else succeeds.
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

pub fn new_world(root: &Path, repo: &str) -> Shared {
    Arc::new(Mutex::new(World {
        repo: repo.to_string(),
        wt_root: root.join("orca-worktrees"),
        head: "0a1b2c3d4e5f6071".into(),
        ..Default::default()
    }))
}
