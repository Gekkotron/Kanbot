//! The board projects the dispatcher works on: repo path, launcher and its project,
//! target branch, Approved cards and the `problem` that keeps a project out
//! (docs/BEHAVIOR.md, A.1.6 and A.1.8).

use std::collections::HashMap;
use std::path::Path;

use super::caps::Candidate;
use super::launchers::Views;
use super::{Ctx, es, real_path};
use crate::domain::launcher::{self, display};
use crate::ext::git;
use crate::ext::launcher::ProjectMeta;
use crate::store::projects;
use crate::store::tasks::{self, ListQuery};

pub const NO_PATH: &str = "board project has no repo path";
pub const NOT_REGISTERED: &str = "repo not registered in super.engineering";

/// The problem of a repo that `launcher` (`se`, `orca`) does not list.
pub fn not_registered(launcher: &str) -> String {
    format!("repo not registered in {}", display(launcher))
}
pub const NO_GH_USER: &str = "set KANBAN_GH_USER to the GitHub account the workers push as";

/// Why the autopilot cannot start a worker on a project, if it cannot. `known` is the
/// primary checkouts the project's `launcher` lists (`None` when not read yet: that check is
/// skipped).
pub fn project_problem(
    path: Option<&str>,
    known: Option<&HashMap<String, String>>,
    gh_user: Option<&str>,
    launcher: &str,
) -> Option<String> {
    let Some(path) = path.filter(|p| Path::new(p).is_dir()) else {
        return Some(NO_PATH.into());
    };
    if known.is_some_and(|m| !m.contains_key(&real_path(path))) {
        return Some(not_registered(launcher));
    }
    gh_user.is_none().then(|| NO_GH_USER.into())
}

/// The project problem for a `blank_worktree_creation` that is not `available`.
pub fn blank_problem(launcher: &str, value: &str) -> Option<String> {
    (value != "available").then(|| {
        format!(
            "{} cannot create worktrees for this project ({value})",
            display(launcher)
        )
    })
}

/// The `blank_worktree_creation` values that are not `available`, by the launcher's project
/// id.
pub fn blocked_blank(meta: &HashMap<String, ProjectMeta>) -> HashMap<String, String> {
    meta.iter()
        .filter_map(|(id, m)| {
            let v = m.blank_worktree_creation.as_deref()?;
            (v != "available").then(|| (id.clone(), v.to_string()))
        })
        .collect()
}

/// A board project as the dispatcher sees it.
#[derive(Debug, Clone)]
pub struct ProjectInfo {
    pub id: String,
    pub name: String,
    pub path: Option<String>,
    pub priority: String,
    pub max_workers: Option<i64>,
    pub description: String,
    pub goal: String,
    /// The app that runs the project's workers: `se` or `orca`.
    pub launcher: &'static str,
    /// The launcher's project id (super.engineering's `--project`, Orca's repo id).
    pub se_project: Option<String>,
    /// The launcher's workspace that holds the project (super.engineering's `--workspace`).
    pub se_workspace: Option<String>,
    pub target: String,
    /// The GitHub account its workers push as: the project's own, else `KANBAN_GH_USER`.
    pub gh_user: Option<String>,
    pub problem: Option<String>,
    pub approved: Vec<Candidate>,
    /// Auto-refill (A.1.8 step 3): top Approved up to `refill_min` from the Backlog.
    pub auto_refill: bool,
    pub refill_min: i64,
}

/// Every project that is not archived and not excluded, with its Approved cards, each
/// looked up in what its own launcher listed (`views`). A project with a problem keeps no
/// target branch and its cards stay where they are; one whose launcher did not answer has
/// the problem `<Name> not reachable`.
pub fn discover(ctx: &Ctx, views: &Views) -> Result<Vec<ProjectInfo>, String> {
    let list = ctx.store.read(|c| projects::list(c, false)).map_err(es)?;
    let none = HashMap::new();
    let no_meta = HashMap::new();
    let mut out = Vec::new();
    for p in list.into_iter().filter(|p| !ctx.cfg.excluded(&p.id)) {
        let kind = launcher::known(&p.launcher);
        let (se, meta, down) = match views.get(kind) {
            Some(Ok(view)) => (&view.primaries, &view.meta, false),
            Some(Err(_)) => (&none, &no_meta, true),
            None => (&none, &no_meta, false),
        };
        let gh_user = ctx.cfg.gh_user_for(p.gh_user.as_deref());
        let mut problem = project_problem(p.path.as_deref(), Some(se), gh_user.as_deref(), kind);
        if down && problem.as_deref() == Some(not_registered(kind).as_str()) {
            problem = Some(format!("{} not reachable", display(kind)));
        }
        let se_id = p.path.as_deref().and_then(|path| se.get(&real_path(path)));
        let project_meta = se_id.and_then(|id| meta.get(id));
        if problem.is_none() {
            problem = project_meta
                .and_then(|m| m.blank_worktree_creation.as_deref())
                .and_then(|v| blank_problem(kind, v));
        }
        let q = ListQuery {
            status: Some("approved"),
            project_id: Some(&p.id),
            ..ListQuery::default()
        };
        let cards = ctx
            .store
            .read(|c| tasks::list(c, &ctx.att_dir, &q))
            .map_err(es)?;
        let approved = cards
            .into_iter()
            .map(|t| Candidate {
                project_id: p.id.clone(),
                project_priority: p.priority.clone(),
                card_id: t.id,
                title: t.title,
                priority: t.priority,
                moved_at: t.moved_at,
            })
            .collect::<Vec<_>>();
        let repo = p.path.clone().unwrap_or_default();
        let (se_project, target) = if problem.is_none() && !approved.is_empty() {
            (
                se.get(&real_path(&repo)).cloned(),
                git::target_branch(&*ctx.cmd, &ctx.cfg.tool_path(), Path::new(&repo)),
            )
        } else {
            (se.get(&real_path(&repo)).cloned(), "main".into())
        };
        out.push(ProjectInfo {
            id: p.id,
            name: p.name,
            path: p.path,
            priority: p.priority,
            max_workers: p.max_workers,
            description: p.description,
            goal: p.goal,
            launcher: kind,
            se_project,
            se_workspace: project_meta.and_then(|m| m.workspace_id.clone()),
            target,
            gh_user,
            problem,
            approved,
            auto_refill: p.auto_refill,
            refill_min: p.refill_min,
        });
    }
    Ok(out)
}

/// `project` with its repo's real target branch. [`discover`] asks git for it only when
/// the project has Approved cards; a start from another column (a comment start, A.1.8
/// step 3) asks here.
pub fn with_target(ctx: &Ctx, project: &ProjectInfo) -> ProjectInfo {
    let mut p = project.clone();
    if p.approved.is_empty()
        && let Some(repo) = p.path.as_deref()
    {
        p.target = git::target_branch(&*ctx.cmd, &ctx.cfg.tool_path(), Path::new(repo));
    }
    p
}

/// The high-priority projects that wait for a slot: Approved cards and a repo the
/// autopilot can start on.
pub fn high_candidates(projects: &[ProjectInfo]) -> Vec<String> {
    projects
        .iter()
        .filter(|p| p.priority == "high" && p.problem.is_none() && !p.approved.is_empty())
        .map(|p| p.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autopilot::launchers::View;
    use crate::autopilot::testutil::Fixture;
    use crate::domain::launcher::{ORCA, SE};
    use crate::ext::cmd::CmdOutput;

    /// What super.engineering alone listed.
    fn se_views(se: &HashMap<String, String>, meta: &HashMap<String, ProjectMeta>) -> Views {
        let view = View {
            primaries: se.clone(),
            meta: meta.clone(),
        };
        Views(vec![(SE, Ok(view))])
    }

    #[test]
    fn problems_in_order_and_unknown_registration_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().into_owned();
        let registered: HashMap<String, String> = [(real_path(&path), "p1".to_string())].into();
        assert_eq!(
            project_problem(None, None, Some("u"), SE).as_deref(),
            Some(NO_PATH)
        );
        assert_eq!(
            project_problem(Some("/nonexistent/dir"), None, Some("u"), SE).as_deref(),
            Some(NO_PATH)
        );
        assert_eq!(
            project_problem(Some(&path), Some(&HashMap::new()), Some("u"), SE).as_deref(),
            Some(NOT_REGISTERED)
        );
        assert_eq!(
            project_problem(Some(&path), Some(&registered), None, SE).as_deref(),
            Some(NO_GH_USER)
        );
        assert_eq!(
            project_problem(Some(&path), Some(&registered), Some("u"), SE),
            None
        );
        assert_eq!(project_problem(Some(&path), None, Some("u"), SE), None);
        assert!(NO_GH_USER.starts_with("set KANBAN_GH_USER "));
        assert_eq!(not_registered(SE), NOT_REGISTERED);
        assert_eq!(
            project_problem(Some(&path), Some(&HashMap::new()), Some("u"), ORCA).as_deref(),
            Some("repo not registered in Orca")
        );
        assert_eq!(
            blank_problem(ORCA, "needs_setup").as_deref(),
            Some("Orca cannot create worktrees for this project (needs_setup)")
        );
    }

    #[test]
    fn each_project_is_looked_up_in_its_own_launcher() {
        let f = Fixture::new();
        let se_repo = f.project("on-se", "normal");
        let orca_repo = f.project("on-orca", "normal");
        f.ctx
            .store
            .write(|tx| {
                tx.execute("UPDATE projects SET launcher='orca' WHERE id='on-orca'", [])?;
                Ok(())
            })
            .unwrap();
        f.card_in("on-se", "a", "approved", "normal");
        f.card_in("on-orca", "b", "approved", "normal");
        let meta = |ws: &str| ProjectMeta {
            workspace_id: Some(ws.into()),
            blank_worktree_creation: Some("available".into()),
        };
        let se = View {
            primaries: [(real_path(&se_repo), "se-1".to_string())].into(),
            meta: [("se-1".to_string(), meta("ws-1"))].into(),
        };
        let orca = View {
            primaries: [(real_path(&orca_repo), "repo-1".to_string())].into(),
            meta: [("repo-1".to_string(), meta("repo-1"))].into(),
        };
        let both = Views(vec![(SE, Ok(se.clone())), (ORCA, Ok(orca))]);
        let list = discover(&f.ctx, &both).unwrap();
        let get = |list: &[ProjectInfo], id: &str| list.iter().find(|p| p.id == id).cloned();
        let on_se = get(&list, "on-se").unwrap();
        assert_eq!(on_se.launcher, SE);
        assert_eq!(on_se.se_project.as_deref(), Some("se-1"));
        assert_eq!(on_se.problem, None);
        let on_orca = get(&list, "on-orca").unwrap();
        assert_eq!(on_orca.launcher, ORCA);
        assert_eq!(on_orca.se_project.as_deref(), Some("repo-1"));
        assert_eq!(on_orca.se_workspace.as_deref(), Some("repo-1"));
        assert_eq!(on_orca.problem, None);

        // Orca does not answer: its project waits, the other one does not.
        let down = Views(vec![(SE, Ok(se)), (ORCA, Err("orca down".into()))]);
        let list = discover(&f.ctx, &down).unwrap();
        assert_eq!(get(&list, "on-se").unwrap().problem, None);
        assert_eq!(
            get(&list, "on-orca").unwrap().problem.as_deref(),
            Some("Orca not reachable")
        );
        // Orca answers but does not list the repo: not registered in Orca.
        let only_se = Views(vec![(SE, Ok(View::default())), (ORCA, Ok(View::default()))]);
        let list = discover(&f.ctx, &only_se).unwrap();
        assert_eq!(
            get(&list, "on-orca").unwrap().problem.as_deref(),
            Some("repo not registered in Orca")
        );
    }

    #[test]
    fn discover_lists_approved_cards_target_and_se_project() {
        let f = Fixture::with(|c| c.exclude = vec!["skipped".into()]);
        let repo = f.project("demo", "high");
        f.project("skipped", "normal");
        f.project("norepo", "normal");
        f.ctx
            .store
            .write(|tx| {
                tx.execute("UPDATE projects SET path=NULL WHERE id='norepo'", [])?;
                Ok(())
            })
            .unwrap();
        let a = f.card_in("demo", "first", "approved", "high");
        f.card_in("demo", "not approved", "backlog", "normal");
        f.card_in("norepo", "x", "approved", "normal");
        f.fake.on(
            &format!("git -C {repo} symbolic-ref"),
            CmdOutput::ok("origin/develop\n"),
        );
        let se: HashMap<String, String> = [(real_path(&repo), "se-1".to_string())].into();
        let meta: HashMap<String, ProjectMeta> = [(
            "se-1".to_string(),
            ProjectMeta {
                workspace_id: Some("ws-1".into()),
                blank_worktree_creation: Some("available".into()),
            },
        )]
        .into();
        let list = discover(&f.ctx, &se_views(&se, &meta)).unwrap();
        let ids: Vec<_> = list.iter().map(|p| p.id.as_str()).collect();
        assert!(ids.contains(&"demo") && ids.contains(&"norepo") && ids.contains(&"default"));
        assert!(!ids.contains(&"skipped"), "excluded projects are left out");
        let demo = list.iter().find(|p| p.id == "demo").unwrap();
        assert_eq!(demo.se_project.as_deref(), Some("se-1"));
        assert_eq!(demo.se_workspace.as_deref(), Some("ws-1"));
        assert_eq!(demo.target, "develop");
        assert_eq!(demo.problem, None);
        assert_eq!(demo.approved.len(), 1);
        assert_eq!(demo.approved[0].card_id, a);
        assert_eq!(demo.approved[0].project_priority, "high");
        let norepo = list.iter().find(|p| p.id == "norepo").unwrap();
        assert_eq!(norepo.problem.as_deref(), Some(NO_PATH));
        assert_eq!(high_candidates(&list), ["demo"]);
        // only the project that can start a worker asked git for its branch
        assert_eq!(f.fake.calls().len(), 1);
    }

    #[test]
    fn a_project_that_cannot_get_blank_worktrees_has_a_problem() {
        let f = Fixture::new();
        let repo = f.project("demo", "normal");
        f.card_in("demo", "x", "approved", "normal");
        let se: HashMap<String, String> = [(real_path(&repo), "se-1".to_string())].into();
        let meta_with = |v: Option<&str>| -> HashMap<String, ProjectMeta> {
            [(
                "se-1".to_string(),
                ProjectMeta {
                    workspace_id: Some("ws-1".into()),
                    blank_worktree_creation: v.map(String::from),
                },
            )]
            .into()
        };
        let problem = |v: Option<&str>| {
            let list = discover(&f.ctx, &se_views(&se, &meta_with(v))).unwrap();
            list.into_iter().find(|p| p.id == "demo").unwrap().problem
        };
        assert_eq!(problem(None), None, "absent: no problem");
        assert_eq!(problem(Some("available")), None);
        assert_eq!(
            problem(Some("needs_setup")).as_deref(),
            Some("super.engineering cannot create worktrees for this project (needs_setup)")
        );
        let blocked = blocked_blank(&meta_with(Some("needs_setup")));
        assert_eq!(blocked["se-1"], "needs_setup");
        assert!(blocked_blank(&meta_with(Some("available"))).is_empty());
    }
}
