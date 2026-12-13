//! The findings still open at merge are filed as one follow-up card (T-561).

use crate::domain::followup::OpenFinding;
use crate::review::Mode;
use crate::review::testutil::*;

/// A full review with a blocking finding and a nit.
const BOOM_AND_NIT: &str = r#"{"structured_output":{"findings":[
    {"severity":"important","file":"a.rs","line":3,"summary":"boom"},
    {"severity":"nit","file":"b.rs","line":9,"summary":"token in the log"}]}}"#;

fn open(file: &str, line: Option<i64>, summary: &str) -> OpenFinding {
    OpenFinding {
        severity: "nit".into(),
        file: file.into(),
        line,
        summary: summary.into(),
    }
}

fn filed(h: &Harness) -> Vec<crate::domain::followup::FollowUp> {
    h.board.followups.lock().unwrap().clone()
}

#[test]
fn a_merge_with_nits_files_them_once_linked_to_the_pr() {
    let h = Harness::new();
    h.world().reviews = [nit_only()].into();
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(h.moves()[0].1, "✅ merged #7 at sha1aaa");
    let asked = filed(&h);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].pr_url, URL);
    assert_eq!(asked[0].findings, [open("a.rs", None, "style")]);
    assert_eq!(
        h.comments().last().unwrap(),
        "📝 1 open finding of PR #7 filed as T-002"
    );
}

#[test]
fn a_clean_merge_files_nothing() {
    let h = Harness::new();
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(h.moves()[0].0, "done");
    assert!(filed(&h).is_empty());
}

#[test]
fn the_nits_of_the_full_review_stay_open_after_a_clean_re_review() {
    let h = Harness::new();
    h.world().reviews = [BOOM_AND_NIT.to_string(), nit_only()].into();
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.moves()[0].1, "✅ merged #7 at sha2bbb");
    // The blocking finding was fixed; the full review's nit and the re-review's are open.
    assert_eq!(
        filed(&h)[0].findings,
        [
            open("b.rs", Some(9), "token in the log"),
            open("a.rs", None, "style")
        ]
    );
    assert_eq!(
        h.comments().last().unwrap(),
        "📝 2 open findings of PR #7 filed as T-002"
    );
}

#[test]
fn no_merge_no_follow_up() {
    let h = Harness::new();
    h.world().reviews = [nit_only()].into();
    h.world().files = vec![".github/workflows/ci.yml".into()];
    assert_eq!(h.run(Mode::Auto), 0);
    assert!(h.moves().is_empty());
    assert!(filed(&h).is_empty());
}

#[test]
fn one_filed_before_is_only_logged() {
    let h = Harness::new();
    h.world().reviews = [nit_only()].into();
    *h.board.followup_result.lock().unwrap() = Ok(("T-002".into(), false));
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(filed(&h).len(), 1);
    assert!(!h.comments().iter().any(|c| c.starts_with("📝")));
    let log = std::fs::read_to_string(h.run_dir().join("runner.log")).unwrap();
    assert!(log.contains("open findings of PR #7 already filed as T-002"));
}

#[test]
fn a_board_refusal_is_a_comment_and_the_merge_stands() {
    let h = Harness::new();
    h.world().reviews = [nit_only()].into();
    *h.board.followup_result.lock().unwrap() = Err("board: down".into());
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(h.moves()[0].0, "done");
    assert_eq!(
        h.comments().last().unwrap(),
        "review: could not file the open findings of PR #7 as a follow-up card: board: down"
    );
}

#[test]
fn the_comment_counts_only_the_findings_that_have_a_summary() {
    let h = Harness::new();
    h.world().reviews = [r#"{"structured_output":{"findings":[
        {"severity":"nit","file":"a.rs","line":null,"summary":"style"},
        {"severity":"nit","file":"b.rs","line":2,"summary":"  "}]}}"#
        .to_string()]
    .into();
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(filed(&h).len(), 1);
    assert_eq!(
        h.comments().last().unwrap(),
        "📝 1 open finding of PR #7 filed as T-002"
    );
}

#[test]
fn findings_without_a_summary_file_nothing() {
    let h = Harness::new();
    h.world().reviews = [
        r#"{"structured_output":{"findings":[{"severity":"nit","file":"a.rs","line":null,"summary":""}]}}"#
            .to_string(),
    ]
    .into();
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(h.moves()[0].0, "done");
    assert!(filed(&h).is_empty());
    assert!(!h.comments().iter().any(|c| c.contains("open finding")));
}
