use serde_json::json;

use super::*;

fn finding(sev: &str, file: &str, line: Option<i64>, summary: &str) -> Finding {
    Finding {
        severity: sev.into(),
        file: file.into(),
        line,
        summary: summary.into(),
    }
}

#[test]
fn schema_is_the_documented_one() {
    assert_eq!(
        verdict_schema().to_string(),
        r#"{"type":"object","required":["findings"],"properties":{"findings":{"type":"array","items":{"type":"object","required":["severity","file","summary"],"properties":{"severity":{"enum":["important","nit"]},"file":{"type":"string"},"line":{"type":["integer","null"]},"summary":{"type":"string"}}}}}}"#
    );
}

/// Every object of `v` closes its properties and requires all of them, and every property
/// has a `type` (OpenAI strict structured outputs).
fn assert_strict(v: &serde_json::Value, at: &str) {
    if let Some(props) = v.get("properties").and_then(|p| p.as_object()) {
        assert_eq!(v["additionalProperties"], json!(false), "{at}");
        let mut keys: Vec<&str> = props.keys().map(String::as_str).collect();
        let mut required: Vec<&str> = v["required"]
            .as_array()
            .unwrap_or_else(|| panic!("{at}: no required"))
            .iter()
            .map(|k| k.as_str().unwrap())
            .collect();
        keys.sort_unstable();
        required.sort_unstable();
        assert_eq!(required, keys, "{at}");
        for (k, p) in props {
            assert!(p.get("type").is_some(), "{at}.{k} has no type");
            assert_strict(p, &format!("{at}.{k}"));
        }
    }
    if let Some(items) = v.get("items") {
        assert_strict(items, &format!("{at}[]"));
    }
}

#[test]
fn the_strict_schema_meets_strict_structured_outputs() {
    let strict = strict_verdict_schema();
    assert_strict(&strict, "$");
    let item = &strict["properties"]["findings"]["items"]["properties"];
    assert_eq!(item["line"]["type"], json!(["integer", "null"]));
    assert_eq!(item["severity"]["enum"], json!(["important", "nit"]));
}

#[test]
fn prompts_carry_the_url_number_and_coauthor() {
    let p = review_prompt("https://github.com/o/r/pull/7", 7);
    assert!(p.starts_with("Review pull request https://github.com/o/r/pull/7 for correctness"));
    assert!(p.contains("`gh pr diff 7`"));
    assert!(p.ends_with("do not post anything to GitHub."));
    let f = fix_prompt("[important] a.rs:3 — bad", "Co <c@x.test>");
    assert!(f.starts_with("[important] a.rs:3 — bad\n\nFix only these."));
    assert!(f.contains("ending with the line `Co-Authored-By: Co <c@x.test>`."));
    assert!(f.ends_with("do not rebase, do not post to GitHub."));
}

#[test]
fn the_first_review_prompt_is_the_documented_one() {
    assert_eq!(
        review_prompt("https://github.com/o/r/pull/7", 7),
        "Review pull request https://github.com/o/r/pull/7 for correctness bugs before it is \
merged. The PR head is checked out in the current directory; read the diff with \
`gh pr diff 7` and read the surrounding code as needed. Look for real defects: logic \
errors, broken edge cases, crashes, races, data loss, security problems, and violations of \
the repo's CLAUDE.md rules. Verify each finding against the code before reporting it. \
Report every finding in the structured output: severity 'important' for a bug that must be \
fixed before merge, 'nit' for anything else (style, minor cleanups). Credential or \
secret exposure, data loss and a regression of an existing behavior are never 'nit': \
report them as 'important', so a fix round handles them. An empty findings list means the \
PR is clean. Do not edit any file and do not post anything to GitHub."
    );
}

/// T-561: findings left as nits are merged as they are, so the review prompts say which
/// ones may never be nits.
#[test]
fn every_claude_review_prompt_says_what_is_never_a_nit() {
    let full = review_prompt("https://github.com/o/r/pull/7", 7);
    let again = rereview_prompt("https://github.com/o/r/pull/7", 7, "a", "b", "[nit] x — y");
    for p in [full, again] {
        assert!(p.contains(SEVERITY_RULE), "{p}");
    }
    assert_eq!(
        SEVERITY_RULE,
        "Credential or secret exposure, data loss and a regression of an existing behavior \
are never 'nit': report them as 'important', so a fix round handles them."
    );
}

#[test]
fn a_re_review_names_the_findings_and_the_range_only() {
    let p = rereview_prompt(
        "https://github.com/o/r/pull/7",
        7,
        "aaa111",
        "bbb222",
        "[important] a.rs:3 — boom",
    );
    assert!(p.starts_with("Re-review pull request https://github.com/o/r/pull/7 after a fix"));
    assert!(p.contains("\n[important] a.rs:3 — boom\n"));
    assert!(p.contains("`git diff aaa111..bbb222`"));
    assert!(p.contains("confirm that each finding above is fixed"));
    assert!(p.contains("check that change for regressions"));
    assert!(p.contains("Do not re-review code that change did not touch"));
    assert!(!p.contains("gh pr diff"));
    assert!(p.ends_with("Do not edit any file and do not post anything to GitHub."));
}

#[test]
fn the_fix_prompt_keeps_checks_in_the_foreground() {
    let f = fix_prompt("[important] a.rs:3 — bad", "Co <c@x.test>");
    assert!(f.contains(
        "Run checks in the foreground and wait for them to finish: no background tasks or \
monitors, and do not end your turn while anything you started is still running."
    ));
}

#[test]
fn a_clean_verdict_has_no_findings() {
    let v = parse_verdict(&json!({"structured_output": {"findings": []}}));
    assert_eq!(v, Verdict::Findings(vec![]));
}

#[test]
fn findings_are_read_with_optional_lines() {
    let v = parse_verdict(&json!({"structured_output": {"findings": [
        {"severity": "important", "file": "a.rs", "line": 4, "summary": "boom"},
        {"severity": "nit", "file": "b.rs", "line": null, "summary": "style"},
        {"severity": "nit", "file": "c.rs", "summary": "no line"},
        {"severity": "nit", "file": "d.rs", "line": true, "summary": "bool line"},
    ]}}));
    let Verdict::Findings(f) = v else {
        panic!("unreadable")
    };
    assert_eq!(f[0].line, Some(4));
    assert_eq!((f[1].line, f[2].line, f[3].line), (None, None, None));
}

#[test]
fn unreadable_verdicts_say_why() {
    let err = |v: serde_json::Value| match parse_verdict(&v) {
        Verdict::Unreadable(e) => e,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        err(json!({"is_error": true, "result": "boom"})),
        "boom".to_string()
    );
    assert_eq!(err(json!({})), "no structured_output");
    assert_eq!(
        err(json!({"structured_output": {"findings": "x"}, "result": "odd"})),
        "odd"
    );
    // One bad item fails the whole verdict.
    let bad = json!({"structured_output": {"findings": [
        {"severity": "nit", "file": "a", "summary": "ok"},
        {"severity": "major", "file": "a", "summary": "bad severity"},
    ]}});
    assert_eq!(err(bad), "no structured_output");
    let long = "x".repeat(500);
    assert_eq!(err(json!({"is_error": true, "result": long})).len(), 300);
}

#[test]
fn a_tool_call_payload_is_named_not_echoed() {
    // T-373: a reviewer without tools answered with the arguments of a file read.
    let call = r#"{"owner":"o","repo":"r","path":"docs/ARCHITECTURE.md"}"#;
    let v = parse_verdict(&json!({
        "is_error": false,
        "result": call,
        "structured_output": serde_json::from_str::<serde_json::Value>(call).unwrap(),
    }));
    let Verdict::Unreadable(why) = v else {
        panic!("{v:?}")
    };
    assert!(why.contains("without a `findings` list"), "{why}");
    assert!(why.contains("owner, path, repo"), "{why}");
    assert!(!why.contains("ARCHITECTURE"), "{why}");
}

#[test]
fn comments_list_findings_and_blocking_ones_are_important() {
    let fs = [
        finding("important", "a.rs", Some(4), "boom"),
        finding("nit", "b.rs", None, "style"),
    ];
    assert_eq!(findings_comment(2, &[]), "🔍 review round 2: clean");
    assert_eq!(
        findings_comment(1, &fs),
        "🔍 review round 1:\n[important] a.rs:4 — boom\n[nit] b.rs — style"
    );
    assert_eq!(blocking(&fs), vec![fs[0].clone()]);
    assert_eq!(findings_text(&blocking(&fs)), "[important] a.rs:4 — boom");
}

#[test]
fn usage_limits_are_recognised() {
    for yes in [
        "Claude AI usage limit reached|1700000000",
        "You've hit your session limit",
        "You have hit your weekly opus-4 limit",
        "the limit will reset at 5pm",
        "API Error: rate_limit_exceeded",
        "Rate limited error from upstream",
        "429 Too Many Requests",
        "{\"type\":\"overloaded_error\"}",
    ] {
        assert!(is_usage_limit(yes), "{yes}");
    }
    for no in [
        "all good",
        "an accurate_limit check",
        "fixed the rate limiter",
        "hit your head",
    ] {
        assert!(!is_usage_limit(no), "{no}");
    }
}
