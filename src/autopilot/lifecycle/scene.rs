//! The stage of the lifecycle scenario: a board on a temp database with the real autopilot
//! runner, the fake world of [`super::world`], and the moves people and the worker make.

use std::sync::{Arc, MutexGuard};

use super::world::{self, PR_URL, Pr, Shared, World};
use crate::autopilot::runner::Runner;
use crate::autopilot::testutil::Fixture;
use crate::store::agent_status::{self, AgentStatus};
use crate::store::projects::{self, ProjectPatch};
use crate::store::task_ops;
use crate::store::workers::Worker;

/// Columns holding a timestamp, as `(table, column)`, moved back by [`Scene::time_passes`].
const CLOCKED: [(&str, &str); 9] = [
    ("tasks", "created_at"),
    ("tasks", "moved_at"),
    ("task_history", "ts"),
    ("workers", "started"),
    ("workers", "ended"),
    ("workers", "gone_since"),
    ("worker_sync", "pushed_at"),
    ("worker_sync", "q_at"),
    ("task_agent_status", "updated_at"),
];

pub struct Scene {
    pub f: Fixture,
    pub world: Shared,
    pub runner: Arc<Runner>,
    pub card: String,
}

impl Scene {
    /// A project `demo` known to super.engineering, with auto-merge on, the autopilot on,
    /// and one card in `status`.
    pub fn new(title: &str, status: &str) -> Self {
        let f = Fixture::new();
        let repo = f.project("demo", "normal");
        f.ctx
            .store
            .write(|tx| {
                projects::update(
                    tx,
                    "demo",
                    &ProjectPatch {
                        auto_merge: Some(true),
                        ..Default::default()
                    },
                )
            })
            .expect("auto-merge on");
        f.settings(&[("autopilot_enabled", 1)]);
        let world = world::new_world(f.dir.path(), &repo);
        world::install(&f.fake, &world);
        let card = f.card_in("demo", title, status, "high");
        let runner = Runner::standard(f.ctx.clone());
        Scene {
            f,
            world,
            runner,
            card,
        }
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        world::lock(&self.world)
    }

    /// `POST /api/autopilot/run`: one sync pass, then one dispatcher run.
    pub fn pass(&self) -> String {
        self.runner.run_now().expect("the autopilot runs")
    }

    /// The board process restarts on the same database: a new store, context and runner.
    pub fn restart(&mut self) {
        self.runner.stop();
        self.f.restart();
        self.runner = Runner::standard(self.f.ctx.clone());
    }

    /// Everything the board recorded happened `secs` earlier (see [`time_passes`]).
    pub fn time_passes(&self, secs: i64) {
        time_passes(&self.f, secs);
    }

    fn worker_actor(&self) -> String {
        format!("claude:{}", self.card)
    }

    fn move_card(&self, to: &str, from: &str, actor: &str) {
        self.f
            .ctx
            .store
            .write(|tx| task_ops::move_to(tx, &self.card, to, actor, None, None, Some(from)))
            .expect("move the card");
    }

    /// A person moves the card (`expected_from` `from`).
    pub fn human_moves(&self, to: &str, from: &str) {
        self.move_card(to, from, "user");
    }

    /// A person comments on the card.
    pub fn human_comments(&self, text: &str) {
        self.f
            .ctx
            .store
            .write(|tx| task_ops::comment(tx, &self.card, text, "user"))
            .expect("comment");
    }

    /// The worker moves its card through the board API.
    pub fn worker_moves(&self, to: &str, from: &str) {
        self.move_card(to, from, &self.worker_actor());
    }

    /// The worker's agent ends its turn with `text` and waits.
    pub fn worker_waits(&self, text: &str) {
        let mut w = self.world();
        let agent = w.agent.as_mut().expect("the worker has an agent");
        agent.state = "idle".into();
        agent.text = text.into();
    }

    /// The worker pushes `sha` and opens the PR (CI pending), links it on the card and
    /// moves the card to Testing.
    pub fn worker_opens_pr(&self, sha: &str) {
        {
            let mut w = self.world();
            w.head = sha.into();
            w.pr = Some(Pr {
                state: "OPEN".into(),
                head: sha.into(),
                ci_green: false,
            });
        }
        self.f
            .ctx
            .store
            .write(|tx| task_ops::add_link(tx, &self.card, "pr", PR_URL))
            .expect("link the PR");
        self.worker_waits("Opened the PR.");
        self.worker_moves("testing", "in_progress");
    }

    /// The worker pushes another commit to the PR branch: CI starts again.
    pub fn worker_pushes(&self, sha: &str) {
        let mut w = self.world();
        w.head = sha.into();
        let pr = w.pr.as_mut().expect("a PR");
        pr.head = sha.into();
        pr.ci_green = false;
    }

    pub fn ci_goes_green(&self) {
        self.world().pr.as_mut().expect("a PR").ci_green = true;
    }

    // --- what the board shows -------------------------------------------

    pub fn status(&self) -> String {
        self.f.status(&self.card)
    }

    pub fn agent_status(&self) -> Option<AgentStatus> {
        self.f
            .ctx
            .store
            .read(|c| agent_status::get(c, &self.card))
            .expect("agent status")
    }

    /// The card's worker rows, oldest first.
    pub fn workers(&self) -> Vec<Worker> {
        let card = self.card.clone();
        self.f
            .ctx
            .store
            .read(|c| {
                let ids: Vec<i64> = c
                    .prepare("SELECT id FROM workers WHERE task_id=?1 ORDER BY id")?
                    .query_map([&card], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                let mut rows = Vec::new();
                for id in ids {
                    rows.extend(crate::store::worker_ops::get(c, id)?);
                }
                Ok(rows)
            })
            .expect("worker rows")
    }

    /// The only worker row of the card: the scenario never starts a second one.
    pub fn worker(&self) -> Worker {
        let mut rows = self.workers();
        assert_eq!(rows.len(), 1, "one worker row for the card: {rows:?}");
        rows.remove(0)
    }

    /// The card's comments.
    pub fn comments(&self) -> Vec<String> {
        self.f
            .comments(&self.card)
            .into_iter()
            .map(|(_, text)| text)
            .collect()
    }

    /// How many of the card's comments start with `prefix`.
    pub fn count_comments(&self, prefix: &str) -> usize {
        self.comments()
            .iter()
            .filter(|c| c.starts_with(prefix))
            .count()
    }
}

/// Everything the board recorded happened `secs` earlier (timestamps have a 1 s resolution
/// and the relay compares them, so the scenarios move the past instead of sleeping).
pub fn time_passes(f: &Fixture, secs: i64) {
    f.ctx
        .store
        .write(|tx| {
            for (table, col) in CLOCKED {
                tx.execute(
                    &format!(
                        "UPDATE {table} SET {col} = strftime('%Y-%m-%dT%H:%M:%S+00:00', \
                         {col}, '-{secs} seconds') WHERE {col} IS NOT NULL"
                    ),
                    [],
                )?;
            }
            Ok(())
        })
        .expect("move the clock");
}
