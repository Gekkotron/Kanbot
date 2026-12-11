//! The review runner (`kanbot review <card> auto`) in the lifecycle scenario: the real
//! [`Run`], with its board calls going straight to the scenario's database (what
//! `HttpBoard` does over REST) and its `gh`, `git` and `claude` calls to the fake world.

use std::path::PathBuf;

use serde_json::Value;

use super::scene::Scene;
use super::world::CLAUDE;
use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::followup::FollowUp;
use crate::domain::review_usage::ReviewCall;
use crate::domain::time::now_iso;
use crate::ext::checkout::ReviewGit;
use crate::ext::claude::Claude;
use crate::ext::gh::Gh;
use crate::review::Mode;
use crate::review::board::Board;
use crate::review::config::ReviewConfig;
use crate::review::deps::Installer;
use crate::review::flow::{Run, Tools};
use crate::review::testutil::FakeClock;
use crate::store::{Store, StoreError, followup, projects, review_usage, task_ops, tasks};

/// The board as the review runner sees it, on the store; writes use the review actor.
struct StoreBoard<'a> {
    store: &'a Store,
    att_dir: PathBuf,
}

impl Board for StoreBoard<'_> {
    fn task(&self, id: &str) -> Result<Value, String> {
        let card = self
            .store
            .read(|c| tasks::get_required(c, &self.att_dir, id, Some(0)))
            .map_err(|e| e.to_string())?;
        serde_json::to_value(card).map_err(|e| e.to_string())
    }

    fn project(&self, id: &str) -> Result<Value, String> {
        let project = self
            .store
            .read(|c| projects::get(c, id))
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no project {id}"))?;
        serde_json::to_value(project).map_err(|e| e.to_string())
    }

    fn comment(&self, id: &str, text: &str) {
        let _ = self
            .store
            .write(|tx| task_ops::comment(tx, id, text, REVIEW_ACTOR));
    }

    fn move_to(&self, id: &str, to: &str, comment: &str, from: &str) -> Result<bool, String> {
        let moved = self.store.write(|tx| {
            task_ops::move_to(tx, id, to, REVIEW_ACTOR, Some(comment), None, Some(from))
        });
        match moved {
            Ok(()) => Ok(true),
            Err(StoreError::Conflict(_)) => Ok(false),
            Err(e) => Err(e.to_string()),
        }
    }

    fn review_usage(&self, id: &str, call: &ReviewCall) {
        let _ = self
            .store
            .write(|tx| review_usage::insert(tx, id, call, &now_iso()));
    }

    fn followup(&self, id: &str, req: &FollowUp) -> Result<(String, bool), String> {
        self.store
            .write(|tx| followup::file(tx, id, req, REVIEW_ACTOR))
            .map_err(|e| e.to_string())
    }
}

impl Scene {
    /// One review run of the card to its end, as the review queue starts it; its exit code.
    pub fn review(&self, mode: Mode) -> i32 {
        let ctx = &self.f.ctx;
        let run_dir = self.f.dir.path().join("review-run");
        std::fs::create_dir_all(&run_dir).expect("run dir");
        let cfg = ReviewConfig::for_tests(self.f.dir.path());
        let cmd = &*self.f.fake;
        let gh = Gh::new(cmd, "/usr/bin".into(), cfg.gh_user.clone());
        gh.review_token().expect("a token");
        let git = ReviewGit::new(cmd, &run_dir, vec![]);
        let claude = Claude::new(cmd, Some(PathBuf::from(CLAUDE)), vec![], None);
        let installer = Installer::default();
        let board = StoreBoard {
            store: &ctx.store,
            att_dir: ctx.att_dir.clone(),
        };
        let clock = FakeClock::default();
        let tools = Tools {
            board: &board,
            gh: &gh,
            git: &git,
            reviewer: &claude,
            fixer: &claude,
            clock: &clock,
            installer: &installer,
        };
        Run::new(tools, &cfg, &self.card, mode, &run_dir).run()
    }
}
