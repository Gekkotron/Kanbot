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
fn the_chat_prompts_say_there_are_no_tools() {
    for sys in [chat_system_prompt(false), chat_system_prompt(true)] {
        assert!(sys.contains("no tools"), "{sys}");
        assert!(sys.contains("never answer with a tool call"), "{sys}");
    }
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
    assert!(limited(Some("RESOURCE_EXHAUSTED: quota"), "").is_some());
    assert!(limited(None, "Quota exceeded for metric").is_some());
    assert!(limited(None, "HTTP 429 too many").is_some());
    assert!(limited(None, "segfault").is_none());
    assert!(limited(None, "error 14290").is_none());
}

#[test]
fn a_transcript_that_quotes_a_429_is_not_a_limit() {
    let transcript = "exec: cargo test\n\
thread 'api' panicked: expected status 429, got 200\n\
fixture: quota exceeded for metric\n\
error: test failed, to rerun pass `--lib`\n\
ERROR: the turn failed: exit status 101\n";
    assert!(limited(None, transcript).is_none());
    assert_eq!(
        error_lines(transcript),
        "ERROR: the turn failed: exit status 101"
    );
}

#[test]
fn a_transcript_that_quotes_a_capitalised_error_429_is_not_a_limit() {
    let transcript = "exec: npm test\n\
Error: Request failed with status code 429\n\
    at createError (node_modules/axios/lib/core/createError.js:16:15)\n\
Fatal: quota exceeded in fixture\n\
ERROR: the turn failed: exit status 1\n\
tokens used: 1234\n";
    assert!(limited(None, transcript).is_none());
    assert_eq!(
        error_lines(transcript),
        "ERROR: the turn failed: exit status 1\ntokens used: 1234"
    );
}

#[test]
fn the_cli_error_line_or_last_line_says_limit() {
    let codex = "exec: cargo test\n\
[2026-12-10T10:00:00] ERROR: stream error: last status: 429 Too Many Requests\n\
tokens used: 1234\n";
    match limited(None, codex) {
        Some(AgentError::Limited(t)) => {
            assert!(t.contains("429 Too Many Requests"), "{t}");
            assert!(!t.contains("cargo test"), "{t}");
        }
        other => panic!("{other:?}"),
    }
    assert!(limited(None, "reading src/a.rs\nYou've hit your usage limit.").is_some());
    assert!(
        limited(
            None,
            "Error when talking to Gemini API: Quota exceeded\ndone"
        )
        .is_some()
    );
    assert!(limited(None, "[API Error: got status: 429]\ndone").is_some());
    assert!(limited(None, "FATAL: RESOURCE_EXHAUSTED\ndone").is_some());
    assert!(is_limit("HTTP/2 429"));
    assert!(is_limit("request failed (429)"));
    assert_eq!(error_lines("  \n"), "");
}

#[test]
fn a_fallback_review_has_its_own_file_stem() {
    let dir = Path::new("/runs");
    let mut req = ReviewReq {
        wt: Path::new("/wt"),
        pr_url: "u",
        number: 1,
        run_dir: dir,
        n: 3,
        diff: "",
        prompt: "",
        rereview: None,
        fallback: false,
    };
    assert_eq!(req.stem(), "review-3");
    req.fallback = true;
    assert_eq!(req.stem(), "review-3-fallback");
}

/// T-561: every reviewer, not only Claude, is told what is never a nit.
#[test]
fn every_review_prompt_says_what_is_never_a_nit() {
    let rule = crate::review::core::SEVERITY_RULE;
    let url = "https://github.com/o/r/pull/7";
    let diff = Path::new("/run/review-1.diff");
    for p in [
        agent_review_prompt(url, diff, None),
        agent_review_prompt(url, diff, Some(&SCOPE)),
        chat_system_prompt(false),
        chat_system_prompt(true),
    ] {
        assert!(p.contains(rule), "{p}");
    }
}
