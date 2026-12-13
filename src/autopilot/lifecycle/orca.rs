//! One card of a project set to Orca, through the real runner against the fake Orca of
//! [`super::orca_world`] (T-642): the dispatcher starts an Orca worker with the brief, the
//! sync tracks it, a comment wakes it, and its worktree is deleted after the merge. Nothing
//! of it goes through super.engineering.

use super::orca_world::{self, ORCA, PR_URL, REPO_ID, SE, Shared, World};
use super::scene::time_passes;
use crate::autopilot::runner::Runner;
use crate::autopilot::testutil::Fixture;
use crate::domain::worker::WorkerState;
use crate::store::agent_status;
use crate::store::projects::{self, ProjectPatch};
use crate::store::task_ops;
use crate::store::workers::Worker;

const FOLLOW_UP: &str = "Please also add a CHANGELOG entry.";

struct Stage {
    f: Fixture,
    world: Shared,
    runner: std::sync::Arc<Runner>,
    card: String,
}

impl Stage {
    fn new() -> Self {
        let f = Fixture::new();
        let repo = f.project("demo", "normal");
        f.ctx
            .store
            .write(|tx| {
                projects::update(
                    tx,
                    "demo",
                    &ProjectPatch {
                        launcher: Some("orca".into()),
                        ..Default::default()
                    },
                )
            })
            .expect("demo on Orca");
        f.settings(&[("autopilot_enabled", 1)]);
        let world = orca_world::new_world(f.dir.path(), &repo);
        orca_world::install(&f.fake, &world);
        let card = f.card_in("demo", "Add the export button", "approved", "high");
        let runner = Runner::standard(f.ctx.clone());
        Stage {
            f,
            world,
            runner,
            card,
        }
    }

    fn world(&self) -> std::sync::MutexGuard<'_, World> {
        orca_world::lock(&self.world)
    }

    fn pass(&self) -> String {
        self.runner.run_now().expect("the autopilot runs")
    }

    fn worker(&self) -> Worker {
        let card = self.card.clone();
        let rows = self
            .f
            .ctx
            .store
            .read(|c| {
                let id: i64 = c.query_row(
                    "SELECT MAX(id) FROM workers WHERE task_id=?1",
                    [&card],
                    |r| r.get(0),
                )?;
                crate::store::worker_ops::get(c, id)
            })
            .expect("worker row");
        rows.expect("a worker row")
    }

    fn moves(&self, to: &str, from: &str, actor: &str) {
        self.f
            .ctx
            .store
            .write(|tx| task_ops::move_to(tx, &self.card, to, actor, None, None, Some(from)))
            .expect("move the card");
    }

    fn worker_moves(&self, to: &str, from: &str) {
        self.moves(to, from, &format!("claude:{}", self.card));
    }

    fn agent_ends_turn(&self, text: &str) {
        let mut w = self.world();
        let agent = w.agent.as_mut().expect("an agent");
        agent.state = "done".into();
        agent.text = text.into();
    }

    fn agent_state(&self) -> String {
        self.f
            .ctx
            .store
            .read(|c| agent_status::get(c, &self.card))
            .expect("agent status")
            .expect("the card shows its worker")
            .state
    }

    fn comments(&self) -> Vec<String> {
        self.f
            .comments(&self.card)
            .into_iter()
            .map(|(_, t)| t)
            .collect()
    }

    /// No command reached super.engineering but its read-only list and probe.
    fn se_untouched(&self) {
        let writes: Vec<String> = self
            .f
            .fake
            .calls()
            .into_iter()
            .filter(|c| c.starts_with(SE))
            .filter(|c| !c.starts_with(&format!("{SE} workspace list")))
            .filter(|c| !c.starts_with(&format!("{SE} agents list --worktree")))
            .collect();
        assert!(writes.is_empty(), "super.engineering was asked: {writes:?}");
    }
}

#[test]
fn an_orca_card_starts_syncs_wakes_and_is_cleaned_up_after_the_merge() {
    let s = Stage::new();

    // Start: an Orca worktree and an Orca agent with the brief.
    let r = s.pass();
    assert!(r.ends_with(&format!("dispatch: started {}", s.card)), "{r}");
    let (path, name) = s.world().worktree.clone().expect("a worktree");
    assert_eq!(s.world().creates, std::slice::from_ref(&name));
    assert_eq!(s.world().launches.len(), 1);
    assert!(
        s.world().launches[0].contains(&s.card),
        "the brief names the card"
    );
    let w = s.worker();
    assert_eq!(w.worktree.as_deref(), Some(path.as_str()));
    assert_eq!(w.target.as_deref(), Some("chat-1"));
    assert_eq!(w.branch.as_deref(), Some(name.as_str()));
    let calls = s.f.fake.calls();
    assert!(
        calls.iter().any(|c| c.starts_with(&format!(
            "{ORCA} worktree create --repo id:{REPO_ID} --name {name}"
        ))),
        "{calls:?}"
    );

    // Sync: the worker is found in Orca.
    s.worker_moves("in_progress", "analyst");
    let r = s.pass();
    assert!(r.starts_with("sync: synced 1 card(s)"), "{r}");
    assert_eq!(s.agent_state(), "working");
    assert!(
        s.f.fake
            .calls()
            .iter()
            .any(|c| c == &format!("{ORCA} agent list --worktree path:{path} --json"))
    );

    // The PR: the card goes to Testing, which releases the worker.
    {
        let mut w = s.world();
        w.head = "b2c3d4e5f6071829".into();
        w.pr = Some(("OPEN".into(), "b2c3d4e5f6071829".into()));
    }
    s.f.ctx
        .store
        .write(|tx| task_ops::add_link(tx, &s.card, "pr", PR_URL))
        .expect("link the PR");
    s.agent_ends_turn("Opened the PR.");
    s.worker_moves("testing", "in_progress");
    let r = s.pass();
    assert!(r.contains(&format!("released {} (done)", s.card)), "{r}");
    assert_eq!(s.worker().state, WorkerState::Done);

    // A comment wakes the released worker: Orca hands it to the same chat.
    time_passes(&s.f, 60);
    s.f.ctx
        .store
        .write(|tx| task_ops::comment(tx, &s.card, FOLLOW_UP, "user"))
        .expect("comment");
    let r = s.pass();
    let sent = s.world().sent.clone();
    assert_eq!(sent.len(), 1, "{r}");
    assert!(sent[0].contains(FOLLOW_UP), "{sent:?}");
    assert_eq!(s.world().launches.len(), 1, "no second agent");
    assert_eq!(s.worker().state, WorkerState::Running);
    assert_eq!(s.f.status(&s.card), "in_progress");

    // The merge: the card is Done and the Orca worktree is removed.
    s.agent_ends_turn("Added the CHANGELOG entry.");
    s.worker_moves("testing", "in_progress");
    s.world().pr = Some(("MERGED".into(), "b2c3d4e5f6071829".into()));
    s.moves("done", "testing", "user");
    let r = s.pass();
    assert!(
        r.contains(&format!("worktrees {} (deleted)", s.card)),
        "{r}"
    );
    assert_eq!(s.world().removed, [format!("{REPO_ID}::{path}")]);
    assert!(!std::path::Path::new(&path).exists());
    assert!(
        s.comments()
            .iter()
            .any(|c| c == &format!("worktree {name} deleted"))
    );
    s.se_untouched();
}

#[test]
fn a_closed_orca_keeps_its_cards_waiting_and_names_orca() {
    let s = Stage::new();
    s.world().down = true;
    let r = s.pass();
    assert!(
        r.ends_with(
            "dispatch: nothing to start; Orca not reachable (orca repo list failed (1): \
             [runtime_unavailable] Orca is not running)"
        ),
        "{r}"
    );
    let status = s.runner.status();
    let error = status["dispatch"]["last_error"]
        .as_str()
        .unwrap_or_default();
    assert!(error.starts_with("skip: Orca not reachable ("), "{status}");
    assert!(s.world().creates.is_empty());
    assert_eq!(s.f.status(&s.card), "approved");
    s.se_untouched();

    // Orca is back: the card starts.
    s.world().down = false;
    let r = s.pass();
    assert!(r.ends_with(&format!("dispatch: started {}", s.card)), "{r}");
}
