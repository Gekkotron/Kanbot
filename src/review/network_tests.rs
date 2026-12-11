//! A GitHub network blip during a review run (T-455): the `gh` call is tried again, and a
//! run that still ends on one blocks the card for the transient retry (A.2.8) instead of
//! crashing and leaving it in Testing.

use crate::ext::cmd::CmdOutput;
use crate::review::Mode;
use crate::review::testutil::*;

const TLS: &str = r#"Post "https://api.github.com/graphql": net/http: TLS handshake timeout"#;

#[test]
fn one_tls_timeout_is_tried_again_and_the_run_merges() {
    let h = Harness::new();
    h.world().pr_view_blips = [TLS.to_string()].into();
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(h.comments(), ["🔍 review round 1: clean"]);
    assert_eq!(h.moves()[0].0, "done");
}

#[test]
fn a_lasting_network_error_blocks_the_card_as_transient() {
    let h = Harness::new();
    h.world().pr_view_fails = true;
    h.world().pr_view_stderr = TLS.into();
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(
        h.moves(),
        [(
            "blocked".to_string(),
            format!("review: network error: gh pr view failed: {TLS}"),
            "testing".to_string()
        )]
    );
    assert!(h.comments().is_empty());
    assert_eq!(h.called("gh pr view"), 3);
}

#[test]
fn a_merge_lost_to_the_network_blocks_as_transient_without_a_second_merge() {
    let h = Harness::new();
    h.world().merge = [CmdOutput::fail(1, TLS)].into();
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(
        h.moves(),
        [(
            "blocked".to_string(),
            format!("review: network error: gh pr merge failed: {TLS}"),
            "testing".to_string()
        )]
    );
    assert_eq!(h.called("gh pr merge https"), 1);
}

/// GitHub's GraphQL 5xx while merging (T-601): the card blocks as a network error, so the
/// A.2.8 retry reads the PR again instead of leaving it Blocked for good.
const GRAPHQL: &str = "GraphQL: Something went wrong while executing your query on 2026-12-10T17:05:34Z. Please include `ab12` when reporting this issue.";

#[test]
fn a_merge_lost_to_a_graphql_outage_blocks_as_transient_without_a_second_merge() {
    let h = Harness::new();
    h.world().merge = [CmdOutput::fail(1, GRAPHQL)].into();
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(
        h.moves(),
        [(
            "blocked".to_string(),
            format!("review: network error: gh pr merge failed: {GRAPHQL}"),
            "testing".to_string()
        )]
    );
    assert_eq!(h.called("gh pr merge https"), 1);
}

/// gh's own offline message (T-569), as `gh pr view` prints it when the machine is offline.
const OFFLINE: &str = "error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com";

#[test]
fn gh_offline_message_is_tried_again_and_the_run_merges() {
    let h = Harness::new();
    h.world().pr_view_blips = [OFFLINE.to_string()].into();
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(h.comments(), ["🔍 review round 1: clean"]);
    assert_eq!(h.moves()[0].0, "done");
}

#[test]
fn a_lasting_gh_offline_message_blocks_the_card_as_transient() {
    let h = Harness::new();
    h.world().pr_view_fails = true;
    h.world().pr_view_stderr = OFFLINE.into();
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(
        h.moves(),
        [(
            "blocked".to_string(),
            format!("review: network error: gh pr view failed: {OFFLINE}"),
            "testing".to_string()
        )]
    );
    assert!(h.comments().is_empty());
    assert_eq!(h.called("gh pr view"), 3);
}
