//! Each claude call's tokens: a `runner.log` (and so `review.log`) line and a board row.

use crate::ext::cmd::CmdOutput;
use crate::review::Mode;
use crate::review::testutil::*;

fn with_usage(answer: &str, input: i64, cost: f64) -> String {
    let mut v: serde_json::Value = serde_json::from_str(answer).unwrap();
    v["usage"] = serde_json::json!({"input_tokens": input, "output_tokens": 20,
        "cache_read_input_tokens": 300, "cache_creation_input_tokens": 40});
    v["total_cost_usd"] = serde_json::json!(cost);
    v["num_turns"] = serde_json::json!(3);
    v["modelUsage"] = serde_json::json!({"claude-sonnet-4-5": {"costUSD": cost}});
    v.to_string()
}

fn usage(h: &Harness) -> Vec<(String, i64, i64)> {
    h.board
        .usage
        .lock()
        .unwrap()
        .iter()
        .map(|c| (c.kind.clone(), c.round, c.input_tokens))
        .collect()
}

fn runner_log(h: &Harness) -> String {
    std::fs::read_to_string(h.run_dir().join("runner.log")).unwrap_or_default()
}

#[test]
fn every_review_and_fix_call_is_logged_and_posted() {
    let h = Harness::new();
    h.world().reviews = [
        with_usage(&important(), 11, 0.5),
        with_usage(CLEAN, 12, 0.25),
    ]
    .into();
    h.world().fix_out = [CmdOutput::ok(with_usage(r#"{"result":"fixed"}"#, 13, 1.0))].into();
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(
        usage(&h),
        [
            ("review".to_string(), 1, 11),
            ("fix".to_string(), 1, 13),
            ("review".to_string(), 2, 12)
        ]
    );
    let log = runner_log(&h);
    assert!(
        log.contains(
            "usage: review 1, model claude-sonnet-4-5, tokens in 11 out 20 cache read 300 \
             write 40, cost $0.5000, 3 turns"
        ),
        "{log}"
    );
    assert!(
        log.contains("usage: fix 1, model claude-sonnet-4-5, tokens in 13"),
        "{log}"
    );
}

#[test]
fn a_conflict_round_is_recorded_as_merge() {
    let h = Harness::new();
    h.world().mergeable = ["MERGEABLE", "CONFLICTING", "MERGEABLE"]
        .map(String::from)
        .into();
    h.world().fix_out = [CmdOutput::ok(with_usage(r#"{"result":"merged"}"#, 7, 0.1))].into();
    assert_eq!(h.run(Mode::Button), 0);
    assert_eq!(usage(&h), [("merge".to_string(), 1, 7)]);
}

#[test]
fn a_review_only_call_is_recorded_too() {
    let h = Harness::new();
    h.world().reviews = [with_usage(CLEAN, 5, 0.2)].into();
    assert_eq!(h.run(Mode::ReviewOnly), 0);
    assert_eq!(usage(&h), [("review".to_string(), 1, 5)]);
}

#[test]
fn an_answer_without_usage_records_nothing_and_the_run_goes_on() {
    let h = Harness::new();
    assert_eq!(h.run(Mode::Button), 0);
    assert!(usage(&h).is_empty());
    assert!(!runner_log(&h).contains("usage:"));
    assert_eq!(h.moves()[0].0, "done");
}
