//! The launchers a dispatcher run reads (docs/BEHAVIOR.md, A.1.8 step 1): one inventory per
//! launcher that a board project uses, so a project's repo, workspace and worktrees come
//! from the app that runs its workers.

use std::collections::HashMap;
use std::time::Duration;

use super::{Ctx, es};
use crate::domain::launcher::{self, LAUNCHERS, SE, display};
use crate::ext::launcher::ProjectMeta;
use crate::store::projects;

/// What one launcher listed this run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    /// `real(path)` of each primary checkout -> the launcher's project id.
    pub primaries: HashMap<String, String>,
    /// The launcher's project id -> its metadata.
    pub meta: HashMap<String, ProjectMeta>,
}

/// Each launcher in use with what it listed, or why it could not be read, in the order of
/// [`LAUNCHERS`] (super.engineering first).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Views(pub Vec<(&'static str, Result<View, String>)>);

impl Views {
    /// What `launcher` listed; `None` when it was not read this run.
    pub fn get(&self, launcher: &str) -> Option<&Result<View, String>> {
        self.0.iter().find(|(k, _)| *k == launcher).map(|(_, v)| v)
    }

    /// The launchers that answered.
    pub fn read(&self) -> impl Iterator<Item = (&'static str, &View)> {
        self.0
            .iter()
            .filter_map(|(k, v)| v.as_ref().ok().map(|view| (*k, view)))
    }

    /// `<Name> not reachable (<error>)` for each launcher that did not answer.
    pub fn down(&self) -> Vec<String> {
        self.0
            .iter()
            .filter_map(|(k, v)| v.as_ref().err().map(|e| unreachable(k, e)))
            .collect()
    }

    /// The launchers that did not answer: their gone workers are not resumed this run.
    pub fn down_kinds(&self) -> Vec<&'static str> {
        self.0
            .iter()
            .filter(|(_, v)| v.is_err())
            .map(|(k, _)| *k)
            .collect()
    }

    /// Whether no launcher answered: nothing can start.
    pub fn all_down(&self) -> bool {
        self.read().next().is_none()
    }
}

/// `<Name> not reachable (<error>)`.
pub fn unreachable(launcher: &str, error: &str) -> String {
    format!("{} not reachable ({error})", display(launcher))
}

/// The launchers of the board projects that are not archived and not excluded, in the order
/// of [`LAUNCHERS`]; super.engineering alone when there are none.
pub fn in_use(ctx: &Ctx) -> Result<Vec<&'static str>, String> {
    let list = ctx.store.read(|c| projects::list(c, false)).map_err(es)?;
    let used: Vec<&'static str> = list
        .iter()
        .filter(|p| !ctx.cfg.excluded(&p.id))
        .map(|p| launcher::known(&p.launcher))
        .collect();
    let kinds: Vec<&'static str> = LAUNCHERS
        .iter()
        .copied()
        .filter(|k| used.contains(k))
        .collect();
    Ok(if kinds.is_empty() { vec![SE] } else { kinds })
}

/// Read the inventory of each launcher in `kinds`.
pub fn read_views(ctx: &Ctx, kinds: &[&'static str], timeout: Duration) -> Views {
    Views(
        kinds
            .iter()
            .map(|&kind| {
                let view = ctx.launcher_named(kind).inventory(timeout).map(|inv| View {
                    primaries: inv.primary_projects(super::real_path),
                    meta: inv.meta,
                });
                (kind, view)
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autopilot::testutil::Fixture;
    use crate::domain::launcher::ORCA;

    fn set_launcher(f: &Fixture, project: &str, launcher: &str) {
        f.ctx
            .store
            .write(|tx| {
                tx.execute(
                    "UPDATE projects SET launcher=?1 WHERE id=?2",
                    [launcher, project],
                )?;
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn launchers_in_use_come_from_open_projects_se_first() {
        let f = Fixture::with(|c| c.exclude = vec!["hidden".into()]);
        f.project("demo", "normal");
        f.project("hidden", "normal");
        assert_eq!(in_use(&f.ctx).unwrap(), [SE]);
        set_launcher(&f, "hidden", ORCA);
        assert_eq!(
            in_use(&f.ctx).unwrap(),
            [SE],
            "an excluded project counts for nothing"
        );
        set_launcher(&f, "demo", ORCA);
        assert_eq!(in_use(&f.ctx).unwrap(), [SE, ORCA]);
        set_launcher(&f, "default", ORCA);
        assert_eq!(in_use(&f.ctx).unwrap(), [ORCA]);
        set_launcher(&f, "demo", SE);
        assert_eq!(in_use(&f.ctx).unwrap(), [SE, ORCA]);
    }

    #[test]
    fn no_open_project_reads_super_engineering_as_before() {
        let f = Fixture::with(|c| c.exclude = vec!["default".into()]);
        assert_eq!(in_use(&f.ctx).unwrap(), [SE]);
    }

    #[test]
    fn views_say_which_launchers_answered() {
        let views = Views(vec![
            (SE, Ok(View::default())),
            (ORCA, Err("orca status failed (0): down".into())),
        ]);
        assert!(views.get(SE).unwrap().is_ok());
        assert!(views.get("nope").is_none());
        assert_eq!(
            views.down(),
            ["Orca not reachable (orca status failed (0): down)"]
        );
        assert!(!views.all_down());
        assert_eq!(views.read().map(|(k, _)| k).collect::<Vec<_>>(), [SE]);
        let none = Views(vec![(ORCA, Err("x".into()))]);
        assert!(none.all_down());
    }
}
