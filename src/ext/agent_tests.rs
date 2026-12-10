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
        None,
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

const SCOPE: Rescope = Rescope {
    old: "sha1aaaaaaa",
    new: "sha2bbbbbbb",
    findings: "[important] a.rs:3 — boom",
};

#[test]
fn a_re_review_prompt_lists_the_findings_and_reads_only_the_fix() {
    let p = agent_review_prompt(
        "https://github.com/o/r/pull/7",
        Path::new("/run/review-2.diff"),
        Some(&SCOPE),
    );
    assert!(p.starts_with("Re-review pull request https://github.com/o/r/pull/7 after a fix"));
    assert!(p.contains("\n[important] a.rs:3 — boom\n"));
    assert!(p.contains("(`git diff sha1aaaaaaa..sha2bbbbbbb`) in /run/review-2.diff"));
    assert!(p.contains("Do not re-review code the fix did not touch"));
    assert!(p.contains("Answer with only a JSON object matching this schema:"));
}

#[test]
fn chat_prompts_switch_to_the_re_review_of_the_fix() {
    assert!(chat_system_prompt(false).starts_with("You review a pull request diff"));
    let sys = chat_system_prompt(true);
    assert!(sys.starts_with("You re-review a pull request after a fix round"));
    assert!(sys.contains("Do not re-review code the fix did not touch"));
    assert_eq!(
        chat_user_prompt("U", "R\n\n", "D", None),
        "Pull request U\n\nR\n\nDiff:\nD"
    );
    assert_eq!(
        chat_user_prompt("U", "", "D", Some(&SCOPE)),
        "Pull request U\n\nFindings to confirm fixed (previous review round, at commit \
sha1aaaaaaa):\n[important] a.rs:3 — boom\n\nDiff of the fix (sha1aaaaaaa..sha2bbbbbbb):\nD"
    );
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
