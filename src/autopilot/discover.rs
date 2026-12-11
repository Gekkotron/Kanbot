//! The board projects the dispatcher works on: repo path, super.engineering project,
//! target branch, Approved cards and the `problem` that keeps a project out
//! (docs/BEHAVIOR.md, A.1.6 and A.1.8).

use std::collections::HashMap;
use std::path::Path;

use super::caps::Candidate;
use super::{Ctx, es, real_path};
use crate::ext::git;
use crate::ext::se_workspace::SeProjectMeta;
use crate::store::projects;
use crate::store::tasks::{self, ListQuery};

pub const NO_PATH: &str = "board project has no repo path";
pub const NOT_REGISTERED: &str = "repo not registered in super.engineering";
pub const NO_GH_USER: &str = "set KANBAN_GH_USER to the GitHub account the workers push as";

/// Why the autopilot cannot start a worker on a project, if it cannot. `se` is the primary
/// checkouts super.engineering knows (`None` when not read yet: that check is skipped).
pub fn project_problem(
    path: Option<&str>,
    se: Option<&HashMap<String, String>>,
    gh_user: Option<&str>,
) -> Option<String> {
    let Some(path) = path.filter(|p| Path::new(p).is_dir()) else {
        return Some(NO_PATH.into());
    };
    if se.is_some_and(|m| !m.contains_key(&real_path(path))) {
        return Some(NOT_REGISTERED.into());
    }
    gh_user.is_none().then(|| NO_GH_USER.into())
}

/// The project problem for a `blank_worktree_creation` that is not `available`.
pub fn blank_problem(value: &str) -> Option<String> {
    (value != "available")
        .then(|| format!("super.engineering cannot create worktrees for this project ({value})"))
}

/// The `blank_worktree_creation` values that are not `available`, by super.engineering
/// project id.
pub fn blocked_blank(meta: &HashMap<String, SeProjectMeta>) -> HashMap<String, String> {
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
    /// The super.engineering project id, for `--project`.
    pub se_project: Option<String>,
    /// The super.engineering workspace that holds the project, for `--workspace`.
    pub se_workspace: Option<String>,
    pub target: String,
    pub problem: Option<String>,
    pub approved: Vec<Candidate>,
    /// Auto-refill (A.1.8 step 3): top Approved up to `refill_min` from the Backlog.
    pub auto_refill: bool,
    pub refill_min: i64,
}

/// Every project that is not archived and not excluded, with its Approved cards. A project
/// with a problem keeps no target branch and its cards stay where they are.
pub fn discover(
    ctx: &Ctx,
    se: &HashMap<String, String>,
    meta: &HashMap<String, SeProjectMeta>,
) -> Result<Vec<ProjectInfo>, String> {
    let list = ctx.store.read(|c| projects::list(c, false)).map_err(es)?;
    let mut out = Vec::new();
    for p in list.into_iter().filter(|p| !ctx.cfg.excluded(&p.id)) {
        let mut problem = project_problem(p.path.as_deref(), Some(se), ctx.cfg.gh_user.as_deref());
        let se_id = p.path.as_deref().and_then(|path| se.get(&real_path(path)));
        let project_meta = se_id.and_then(|id| meta.get(id));
        if problem.is_none() {
            problem = project_meta
                .and_then(|m| m.blank_worktree_creation.as_deref())
                .and_then(blank_problem);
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
            se_project,
            se_workspace: project_meta.and_then(|m| m.workspace_id.clone()),
            target,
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
    use crate::autopilot::testutil::Fixture;
    use crate::ext::cmd::CmdOutput;

    #[test]
    fn problems_in_order_and_unknown_registration_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().into_owned();
        let registered: HashMap<String, String> = [(real_path(&path), "p1".to_string())].into();
        assert_eq!(
            project_problem(None, None, Some("u")).as_deref(),
            Some(NO_PATH)
        );
        assert_eq!(
            project_problem(Some("/nonexistent/dir"), None, Some("u")).as_deref(),
            Some(NO_PATH)
        );
        assert_eq!(
            project_problem(Some(&path), Some(&HashMap::new()), Some("u")).as_deref(),
            Some(NOT_REGISTERED)
        );
        assert_eq!(
            project_problem(Some(&path), Some(&registered), None).as_deref(),
            Some(NO_GH_USER)
        );
        assert_eq!(
            project_problem(Some(&path), Some(&registered), Some("u")),
            None
        );
        assert_eq!(project_problem(Some(&path), None, Some("u")), None);
        assert!(NO_GH_USER.starts_with("set KANBAN_GH_USER "));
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
        let meta: HashMap<String, SeProjectMeta> = [(
            "se-1".to_string(),
            SeProjectMeta {
                workspace_id: Some("ws-1".into()),
                blank_worktree_creation: Some("available".into()),
            },
        )]
        .into();
        let list = discover(&f.ctx, &se, &meta).unwrap();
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
        let meta_with = |v: Option<&str>| -> HashMap<String, SeProjectMeta> {
            [(
                "se-1".to_string(),
                SeProjectMeta {
                    workspace_id: Some("ws-1".into()),
                    blank_worktree_creation: v.map(String::from),
                },
            )]
            .into()
        };
        let problem = |v: Option<&str>| {
            let list = discover(&f.ctx, &se, &meta_with(v)).unwrap();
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
