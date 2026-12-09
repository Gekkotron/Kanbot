//! The one pull-request URL resolver the sync, the cleanup and the status share
//! (docs/ARCHITECTURE.md, "Sync, cleanup, review").

use std::path::Path;

use crate::ext::gh::Gh;
use crate::store::tasks::Link;

/// `https://github.com/<owner>/<repo>/pull/<n>`, nothing else.
pub fn is_pr_url(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("https://github.com/") else {
        return false;
    };
    let parts: Vec<&str> = rest.split('/').collect();
    matches!(parts.as_slice(), [owner, repo, "pull", n]
        if !owner.is_empty() && !repo.is_empty()
            && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Where a card's PR may be known from, in order of trust.
pub struct PrSources<'a> {
    /// `workers.pr` of the card's worker.
    pub worker_pr: Option<&'a str>,
    /// The card's links.
    pub links: &'a [Link],
    /// `pr_url` of the card's agent status.
    pub agent_pr: Option<&'a str>,
}

/// Every valid PR URL among the worker row, the card's `pr` links and the agent status, in
/// that order, without repeats.
pub fn all_pr_urls(src: &PrSources) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let links = src
        .links
        .iter()
        .filter(|l| l.type_ == "pr")
        .map(|l| l.value.as_str());
    for u in src.worker_pr.into_iter().chain(links).chain(src.agent_pr) {
        if is_pr_url(u) && !out.iter().any(|o| o == u) {
            out.push(u.to_string());
        }
    }
    out
}

/// The first valid PR URL among the worker row, the card's `pr` links and the agent status.
pub fn known_pr_url(src: &PrSources) -> Option<String> {
    src.worker_pr
        .into_iter()
        .chain(
            src.links
                .iter()
                .filter(|l| l.type_ == "pr")
                .map(|l| l.value.as_str()),
        )
        .chain(src.agent_pr)
        .find(|u| is_pr_url(u))
        .map(String::from)
}

/// [`known_pr_url`], then `gh pr list --head <branch>` run in the worktree when a branch
/// is given.
pub fn resolve_pr_url(
    src: &PrSources,
    lookup: Option<(&Gh, &Path, &str)>,
) -> Result<Option<String>, String> {
    if let Some(url) = known_pr_url(src) {
        return Ok(Some(url));
    }
    let Some((gh, worktree, branch)) = lookup.filter(|(_, _, b)| !b.is_empty()) else {
        return Ok(None);
    };
    Ok(gh.pr_for_branch(worktree, branch)?.filter(|u| is_pr_url(u)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::FakeCmd;
    use crate::ext::cmd::CmdOutput;

    fn link(t: &str, v: &str) -> Link {
        Link {
            type_: t.into(),
            value: v.into(),
        }
    }

    const PR1: &str = "https://github.com/o/r/pull/1";
    const PR2: &str = "https://github.com/o/r/pull/2";
    const PR3: &str = "https://github.com/o/r/pull/3";

    #[test]
    fn url_shape() {
        assert!(is_pr_url(PR1));
        for bad in [
            "http://github.com/o/r/pull/1",
            "https://github.com/o/r/pull/",
            "https://github.com/o/r/pull/x",
            "https://github.com/o/r/issues/1",
            "https://github.com/o/r/pull/1/files",
            "https://github.com//r/pull/1",
            "https://gitlab.com/o/r/pull/1",
            "",
        ] {
            assert!(!is_pr_url(bad), "{bad}");
        }
    }

    #[test]
    fn order_is_worker_row_then_card_link_then_agent_status() {
        let links = [link("doc", PR3), link("pr", "not a url"), link("pr", PR2)];
        let src = PrSources {
            worker_pr: Some(PR1),
            links: &links,
            agent_pr: Some(PR3),
        };
        assert_eq!(known_pr_url(&src).as_deref(), Some(PR1));
        let src = PrSources {
            worker_pr: Some("junk"),
            ..src
        };
        assert_eq!(known_pr_url(&src).as_deref(), Some(PR2));
        let src = PrSources { links: &[], ..src };
        assert_eq!(known_pr_url(&src).as_deref(), Some(PR3));
        let none = PrSources {
            worker_pr: None,
            links: &[],
            agent_pr: None,
        };
        assert_eq!(known_pr_url(&none), None);
    }

    #[test]
    fn branch_lookup_is_the_last_resort() {
        let fake = FakeCmd::new();
        fake.on(
            "gh pr list",
            CmdOutput::ok(format!(r#"[{{"url":"{PR3}"}}]"#)),
        );
        let gh = Gh::new(&fake, "/bin".into(), None);
        let none = PrSources {
            worker_pr: None,
            links: &[],
            agent_pr: None,
        };
        let wt = Path::new("/wt");
        assert_eq!(resolve_pr_url(&none, None), Ok(None));
        assert_eq!(resolve_pr_url(&none, Some((&gh, wt, ""))), Ok(None));
        assert_eq!(fake.calls().len(), 0);
        assert_eq!(
            resolve_pr_url(&none, Some((&gh, wt, "feat/x")))
                .unwrap()
                .as_deref(),
            Some(PR3)
        );
        let known = PrSources {
            worker_pr: Some(PR1),
            ..none
        };
        resolve_pr_url(&known, Some((&gh, wt, "feat/x"))).unwrap();
        assert_eq!(fake.calls().len(), 1, "a known URL needs no gh call");
    }
}
