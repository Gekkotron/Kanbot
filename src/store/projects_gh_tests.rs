//! A project's own GitHub account (docs/BEHAVIOR.md, B.1.1 and B.1.9).

use super::projects::{self, NewProject, ProjectPatch};
use super::testutil::temp_store;

#[test]
fn a_project_sets_and_clears_its_github_account() {
    let (_d, s) = temp_store();
    s.write(|tx| projects::create(tx, &NewProject::new("demo", "Demo")))
        .unwrap();
    let gh = |v: &str| ProjectPatch {
        gh_user: Some(v.into()),
        ..Default::default()
    };
    let p = s.read(|c| projects::get_required(c, "demo")).unwrap();
    assert_eq!(p.gh_user, None, "the board default until set");
    let p = s
        .write(|tx| projects::update(tx, "demo", &gh(" alt-bot ")))
        .unwrap();
    assert_eq!(p.gh_user.as_deref(), Some("alt-bot"));
    assert_eq!(
        s.read(|c| projects::gh_user_of(c, "demo"))
            .unwrap()
            .as_deref(),
        Some("alt-bot")
    );
    let err = s
        .write(|tx| projects::update(tx, "demo", &gh("$(id)")))
        .unwrap_err();
    assert!(
        err.to_string()
            .starts_with("gh_user must be a GitHub login"),
        "{err}"
    );
    let p = s.write(|tx| projects::update(tx, "demo", &gh(""))).unwrap();
    assert_eq!(p.gh_user, None);
    assert_eq!(s.read(|c| projects::gh_user_of(c, "demo")).unwrap(), None);
    assert_eq!(s.read(|c| projects::gh_user_of(c, "gone")).unwrap(), None);
}
