use super::*;

#[test]
fn json_in_finds_the_first_object_through_fences_and_prose() {
    assert_eq!(json_in("{\"a\":1}"), Some(json!({"a": 1})));
    assert_eq!(
        json_in("Here:\n```json\n{\"findings\": []}\n```\nbye {\"x\":2}"),
        Some(json!({"findings": []}))
    );
    assert_eq!(
        json_in("not {json} then {\"b\":{\"c\":2}}"),
        Some(json!({"b": {"c": 2}}))
    );
    assert_eq!(json_in("[1,2]"), None);
    assert_eq!(json_in(""), None);
}

#[test]
fn prompts_carry_the_diff_path_schema_and_no_commit_rule() {
    let p = agent_review_prompt(
        "https://github.com/o/r/pull/7",
        Path::new("/run/review-1.diff"),
    );
    assert!(p.starts_with("Review pull request https://github.com/o/r/pull/7"));
    assert!(p.contains("read the diff in /run/review-1.diff"));
    assert!(p.contains("Answer with only a JSON object matching this schema:"));
    assert!(p.contains("\"findings\""));
    let f = agent_fix_prompt("[important] a — b");
    assert!(f.starts_with("[important] a — b"));
    assert!(f.contains("Do not commit: leave your changes in the working tree"));
    assert!(!f.contains("Co-Authored-By"));
}

#[test]
fn normalise_makes_a_verdict_parse_verdict_reads() {
    let v = normalise("```json\n{\"findings\":[]}\n```", true);
    assert_eq!(core::parse_verdict(&v), core::Verdict::Findings(vec![]));
    let bad = normalise("looks fine to me", true);
    assert_eq!(bad["is_error"], true);
    assert!(matches!(
        core::parse_verdict(&bad),
        core::Verdict::Unreadable(_)
    ));
    assert_eq!(normalise("", true)["result"], "no output");
    assert_eq!(
        normalise("done", false),
        json!({"is_error": false, "result": "done"})
    );
}

#[test]
fn limits_are_recognised() {
    assert!(limited("RESOURCE_EXHAUSTED: quota").is_some());
    assert!(limited("Quota exceeded for metric").is_some());
    assert!(limited("HTTP 429 too many").is_some());
    assert!(limited("segfault").is_none());
    assert!(limited("error 14290").is_none());
}
