//! Which launcher each tracked card's worker runs in, and which launchers answer, for one sync
//! pass (docs/BEHAVIOR.md, A.1.3). The preflight probes super.engineering whenever a project
//! uses it (as it always did) and every other launcher that has tracked workers. A launcher
//! that does not answer, at the preflight or mid-pass, only holds back its own cards.

use std::collections::HashMap;

use super::launchers;
use super::sync_util::clip;
use super::{Ctx, es};
use crate::domain::launcher::{self, LAUNCHERS, SE, display};
use crate::ext::launcher::Launcher;
use crate::store::{projects, worker_ops};

/// Characters of a launcher error kept in the pass message.
const ERROR_CHARS: usize = 200;

/// A launcher that stopped answering this pass.
struct Down {
    kind: &'static str,
    error: String,
    /// It answered the preflight and failed later.
    mid_pass: bool,
    /// The open cards left for the next pass.
    skipped: Vec<String>,
}

pub(super) struct Routes<'a> {
    /// Board project id -> its launcher.
    kinds: HashMap<String, &'static str>,
    apps: Vec<(&'static str, Box<dyn Launcher + 'a>)>,
    down: Vec<Down>,
}

impl<'a> Routes<'a> {
    /// The launcher of every board project (archived ones too: their workers still sync).
    /// Fails when the board cannot be read.
    pub fn new(ctx: &'a Ctx) -> Result<Self, String> {
        let list = ctx.store.read(|c| projects::list(c, true)).map_err(es)?;
        let kinds = list
            .iter()
            .map(|p| (p.id.clone(), launcher::known(&p.launcher)))
            .collect();
        let apps = LAUNCHERS
            .iter()
            .map(|&k| (k, ctx.launcher_named(k)))
            .collect();
        Ok(Routes {
            kinds,
            apps,
            down: Vec::new(),
        })
    }

    /// The launcher of board project `project_id` (`se` for a project that is gone).
    pub fn kind(&self, project_id: &str) -> &'static str {
        self.kinds.get(project_id).copied().unwrap_or(SE)
    }

    pub fn app(&self, kind: &str) -> &dyn Launcher {
        let i = self.apps.iter().position(|(k, _)| *k == kind).unwrap_or(0);
        &*self.apps[i].1
    }

    /// Probe each launcher the pass needs. `Err` (the pass message) when none answers.
    pub fn probe(&mut self, ctx: &Ctx) -> Result<(), String> {
        let board = |e: String| format!("skip: board or super.engineering not reachable ({e})");
        let tracked = ctx
            .store
            .read(worker_ops::tracked)
            .map_err(|e| board(es(e)))?;
        let in_use = launchers::in_use(ctx).map_err(board)?;
        let probed: Vec<&'static str> = LAUNCHERS
            .iter()
            .copied()
            .filter(|&k| {
                (k == SE && in_use.contains(&SE))
                    || tracked.iter().any(|w| self.kind(&w.project_id) == k)
            })
            .collect();
        for &kind in &probed {
            if let Err(error) = self.app(kind).probe(&ctx.cfg.root) {
                self.down.push(Down {
                    kind,
                    error,
                    mid_pass: false,
                    skipped: Vec::new(),
                });
            }
        }
        if probed.is_empty() || self.down.len() < probed.len() {
            return Ok(());
        }
        let mut parts = self
            .down
            .iter()
            .map(|d| launchers::unreachable(d.kind, &d.error));
        let first = parts.next().unwrap_or_default();
        let rest: String = parts.map(|p| format!("; {p}")).collect();
        Err(format!("skip: board or {first}{rest}"))
    }

    pub fn is_down(&self, kind: &str) -> bool {
        self.down.iter().any(|d| d.kind == kind)
    }

    /// `kind` stopped answering mid-pass with `error`.
    pub fn went_down(&mut self, kind: &'static str, error: String) {
        tracing::warn!("sync: {} stopped answering: {error}", display(kind));
        self.down.push(Down {
            kind,
            error,
            mid_pass: true,
            skipped: Vec::new(),
        });
    }

    /// The open card `id` waits for `kind`, which does not answer.
    pub fn skip(&mut self, kind: &str, id: &str) {
        if let Some(d) = self.down.iter_mut().find(|d| d.kind == kind) {
            d.skipped.push(id.to_string());
        }
    }

    /// The launchers that do not answer: the cleanup leaves their worktrees alone.
    pub fn down_kinds(&self) -> Vec<&'static str> {
        self.down.iter().map(|d| d.kind).collect()
    }

    /// `skip: <Name> not reachable[ mid-pass] (<error>); skipped T-1, T-2` per launcher that
    /// does not answer, in the order of [`LAUNCHERS`]; `None` when all answered.
    pub fn message(&self) -> Option<String> {
        let parts: Vec<String> = LAUNCHERS
            .iter()
            .filter_map(|k| self.down.iter().find(|d| d.kind == *k))
            .map(|d| {
                tracing::warn!(
                    "sync: {} not reachable, skipping {} card(s) ({}): {}",
                    display(d.kind),
                    d.skipped.len(),
                    d.skipped.join(", "),
                    d.error
                );
                let when = if d.mid_pass { " mid-pass" } else { "" };
                let mut part = format!(
                    "skip: {} not reachable{when} ({})",
                    display(d.kind),
                    clip(&d.error, ERROR_CHARS)
                );
                if !d.skipped.is_empty() {
                    part.push_str(&format!("; skipped {}", d.skipped.join(", ")));
                }
                part
            })
            .collect();
        (!parts.is_empty()).then(|| parts.join("; "))
    }
}
