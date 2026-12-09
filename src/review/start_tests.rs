//! Which PR the review runner takes when a card links PRs in several repos (T-400).

use serde_json::json;

use crate::review::Mode;
use crate::review::testutil::*;

const GATEWAY: &str = "https://github.com/bot/gateway/pull/2";

/// A card whose worker reported the PR of another repo, with both PRs linked.
fn two_repo_card() -> serde_json::Value {
    let mut c = card("testing");
    c["agent"] = json!({ "pr_url": GATEWAY });
    c["links"] = json!([
        {"type": "pr", "value": GATEWAY},
        {"type": "pr", "value": URL},
    ]);
    c
}

#[test]
fn only_the_project_repo_pr_is_reviewed_and_the_other_is_listed() {
    let h = Harness::new();
    h.world().origin = "git@github.com-alias:bot/r.git\n".into();
    h.set_card(two_repo_card());
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(
        h.comments(),
        [
            format!("review: PR in another repo, review it there: {GATEWAY}"),
            "🔍 review round 1: clean".to_string(),
        ]
    );
    assert_eq!(h.moves()[0].0, "done");
    assert_eq!(h.called("bot/gateway"), 0);
    assert_eq!(h.called(&format!("gh pr merge {URL}")), 1);
}

#[test]
fn a_card_with_only_other_repo_prs_is_left_in_testing() {
    let h = Harness::new();
    h.world().origin = "https://github.com/BOT/R.git".into();
    let mut c = card("testing");
    c["agent"] = json!({ "pr_url": GATEWAY });
    c["links"] = json!([{"type": "pr", "value": "https://github.com/bot/docs/pull/9"}]);
    h.set_card(c);
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(
        h.comments(),
        [format!(
            "review: PR in another repo, review it there: {GATEWAY}\n\
review: PR in another repo, review it there: https://github.com/bot/docs/pull/9\n\
review: no PR of BOT/R on this card, nothing to merge"
        )]
    );
    assert!(h.moves().is_empty());
    assert_eq!(h.called("gh pr"), 0);
    assert_eq!(h.called("fetch"), 0);
}

#[test]
fn the_project_repo_matches_without_case_and_the_agent_pr_still_wins() {
    let h = Harness::new();
    h.world().origin = "https://github.com/Bot/R".into();
    let mut c = card("testing");
    c["agent"] = json!({ "pr_url": URL });
    c["links"] = json!([
        {"type": "pr", "value": "https://github.com/bot/r/pull/3"},
        {"type": "pr", "value": URL},
    ]);
    h.set_card(c);
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.comments(), ["🔍 review round 1: clean"]);
    assert_eq!(
        h.called(&format!("gh pr view {URL}")),
        h.called("gh pr view")
    );
}

#[test]
fn an_unknown_origin_keeps_the_old_choice() {
    let h = Harness::new();
    let mut c = card("testing");
    c["agent"] = json!({ "pr_url": GATEWAY });
    h.set_card(c);
    h.world().checkout_fails = true;
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(h.called("git -C /repo remote get-url origin"), 1);
    assert_eq!(h.called(&format!("gh pr view {GATEWAY}")), 1);
    assert_eq!(h.moves()[0].0, "blocked");
}
