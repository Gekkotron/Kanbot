use super::*;

fn key_of(f: Failure) -> (&'static str, &'static str) {
    (f.class.key(), f.kind)
}

#[test]
fn every_wording_keeps_its_class() {
    let rows: &[(&str, &str, &str)] = &[
        // gh_net: network blips
        (
            r#"Post "https://api.github.com/graphql": net/http: TLS handshake timeout"#,
            "network",
            "timeout",
        ),
        (
            "dial tcp 140.82.121.6:443: connect: operation timed out",
            "network",
            "timeout",
        ),
        (
            "read tcp 10.0.0.2:5000->140.82.121.6:443: read: connection reset by peer",
            "network",
            "connection",
        ),
        (
            "dial tcp: lookup api.github.com: no such host",
            "network",
            "dns",
        ),
        (
            "dial tcp 140.82.121.6:443: i/o timeout",
            "network",
            "timeout",
        ),
        (
            "HTTP 502: Bad Gateway (https://api.github.com/graphql)",
            "api_outage",
            "server",
        ),
        (
            "non-200 OK status code: 503 Service Unavailable body: \"\"",
            "api_outage",
            "server",
        ),
        ("HTTP 504: Gateway Timeout", "api_outage", "server"),
        (
            "GraphQL: Something went wrong while executing your query on 2026-12-10T17:05:34Z. Please include `ab12` when reporting this issue.",
            "api_outage",
            "graphql",
        ),
        // git's `fatal: unable to access` prefix is not a class: the cause after it decides
        (
            "fatal: unable to access 'https://github.com/o/r/': Could not resolve host: github.com",
            "network",
            "dns",
        ),
        (
            "fatal: unable to access 'https://github.com/o/r/': Failed to connect to github.com port 443 after 75001 ms: Couldn't connect to server",
            "network",
            "connection",
        ),
        (
            "fatal: unable to access 'https://github.com/o/r/': SSL certificate problem: self signed certificate in certificate chain",
            "permanent",
            "unknown",
        ),
        (
            "fatal: unable to access 'https://github.com/o/r/': The requested URL returned error: 404",
            "permanent",
            "unknown",
        ),
        (
            "fatal: unable to access 'https://github.com/o/r/': The requested URL returned error: 407",
            "permanent",
            "unknown",
        ),
        (
            "Post \"https://api.github.com/graphql\": unexpected EOF",
            "network",
            "connection",
        ),
        (
            "error connecting to api.github.com",
            "network",
            "connection",
        ),
        (
            "check your internet connection or https://githubstatus.com",
            "network",
            "connection",
        ),
        // gh_net: real answers
        ("", "permanent", "unknown"),
        (
            "GraphQL: Could not resolve to a PullRequest with the number of 7. (repository.pullRequest)",
            "permanent",
            "unknown",
        ),
        (
            "HTTP 404: Not Found (https://api.github.com/repos/o/r/actions/jobs/1)",
            "permanent",
            "repo_denied",
        ),
        ("HTTP 401: Bad credentials", "permanent", "auth"),
        (
            "Pull request is not mergeable",
            "permanent",
            "merge_conflict",
        ),
        (
            "no checks reported on the 'feat/x' branch",
            "permanent",
            "unknown",
        ),
        // stopped.rs
        (
            "API Error: Your computer went to sleep mid-response",
            "network",
            "sleep",
        ),
        (
            r#"API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
            "api_outage",
            "overloaded",
        ),
        ("API Error: Connection error.", "network", "connection"),
        (
            "API Error: Connection lost mid-response. The response above may be incomplete.",
            "network",
            "connection",
        ),
        (
            "API Error: connection closed by peer",
            "network",
            "connection",
        ),
        ("API Error: Request timed out.", "network", "timeout"),
        (
            r#"API Error: 500 {"type":"error","error":{"type":"api_error","message":"Internal server error"}}"#,
            "api_outage",
            "server",
        ),
        ("API Error: 503 upstream", "api_outage", "server"),
        ("API Error (502 Bad Gateway)", "api_outage", "server"),
        (
            "API Error: Output blocked by content filtering policy",
            "permanent",
            "content_filter",
        ),
        (
            "API Error: Claude Code is unable to respond to this request, which appears to violate our Usage Policy",
            "permanent",
            "content_filter",
        ),
        (
            r#"API Error: 400 {"error":{"message":"prompt is too long: 5000 tokens"}}"#,
            "permanent",
            "bad_request",
        ),
        ("API Error: 401 authentication_error", "permanent", "auth"),
        ("API Error: 5000 is not a status", "permanent", "unknown"),
        // se
        (
            "se workspace list failed (4): could not configure socket: Invalid argument (os error 22)",
            "network",
            "socket",
        ),
        (
            "se worktree delete failed (4): could not verify app instance",
            "api_outage",
            "se",
        ),
        (
            "se agents list failed (4): could not verify app instance PID 1: could not read response headers",
            "api_outage",
            "se",
        ),
        (
            "se worktree close failed (1): Connection refused",
            "network",
            "connection",
        ),
        (
            "se workspace list failed (signal): timed out",
            "network",
            "timeout",
        ),
        (
            "se layout run failed (1): Operation Timed Out",
            "network",
            "timeout",
        ),
        (
            "se layout run failed (4): connection timed out",
            "network",
            "timeout",
        ),
        ("se x failed (1): broken pipe", "network", "connection"),
        (
            "se worktree delete failed (2): worktree has uncommitted changes",
            "permanent",
            "unknown",
        ),
        (
            "se not runnable (No such file or directory)",
            "permanent",
            "unknown",
        ),
        // review core: usage limits
        (
            "Claude AI usage limit reached|1700000000",
            "usage_limit",
            "usage_limit",
        ),
        (
            "You've hit your session limit",
            "usage_limit",
            "usage_limit",
        ),
        (
            "You have hit your weekly opus-4 limit",
            "usage_limit",
            "usage_limit",
        ),
        ("the limit will reset at 5pm", "usage_limit", "usage_limit"),
        (
            "API Error: rate_limit_exceeded",
            "usage_limit",
            "rate_limit",
        ),
        (
            "Rate limited error from upstream",
            "usage_limit",
            "rate_limit",
        ),
        ("429 Too Many Requests", "usage_limit", "rate_limit"),
        (r#"{"type":"overloaded_error"}"#, "api_outage", "overloaded"),
        ("all good", "permanent", "unknown"),
        ("an accurate_limit check", "permanent", "unknown"),
        ("fixed the rate limiter", "permanent", "unknown"),
        ("hit your head", "permanent", "unknown"),
        // agent.rs limit_re
        ("RESOURCE_EXHAUSTED", "usage_limit", "usage_limit"),
        ("Quota exceeded", "usage_limit", "usage_limit"),
        ("429", "usage_limit", "rate_limit"),
        // overnight texts
        ("Claude usage limit reached", "usage_limit", "usage_limit"),
        ("API Error: 400 bad", "permanent", "bad_request"),
        ("HTTP 400", "permanent", "bad_request"),
        ("The requested URL returned error: 401", "permanent", "auth"),
        (
            "CONFLICT (content): Merge conflict in a.rs",
            "permanent",
            "merge_conflict",
        ),
        (
            "error[E0308]: mismatched types",
            "permanent",
            "test_failure",
        ),
        ("could not compile kanbot", "permanent", "test_failure"),
        (
            "the PR branch x is missing on the remote",
            "permanent",
            "missing_ref",
        ),
        ("Could not resolve host: github.com", "network", "dns"),
        ("503 Service Unavailable", "api_outage", "server"),
        (
            "se layout run tabs failed (4): could not configure socket: Invalid argument (os error 22)",
            "network",
            "socket",
        ),
        ("HTTP 429", "usage_limit", "rate_limit"),
        (
            "Error: Request failed with status code 429",
            "usage_limit",
            "rate_limit",
        ),
        ("HTTP 5000", "permanent", "unknown"),
        ("T-429 is done", "permanent", "unknown"),
        // settled #8
        (
            "fatal: unable to access 'https://github.com/o/r/': The requested URL returned error: 403",
            "permanent",
            "auth",
        ),
        (
            "HTTP 403: API rate limit exceeded",
            "usage_limit",
            "rate_limit",
        ),
        (
            "fatal: couldn't find remote ref feat/x",
            "permanent",
            "missing_ref",
        ),
        (
            "test result: FAILED. 3 passed; 1 failed",
            "permanent",
            "test_failure",
        ),
        ("2 tests failed", "permanent", "test_failure"),
        ("test failed: store::claims", "permanent", "test_failure"),
        // "tests? failed" and "test result: failed" only as whole words
        (
            "503 Service Unavailable: the latest failed",
            "api_outage",
            "server",
        ),
        (
            "connection reset by peer; fastest failed",
            "network",
            "connection",
        ),
        (
            "503 Service Unavailable; latest result: failed",
            "api_outage",
            "server",
        ),
        ("the build timeout was raised", "permanent", "unknown"),
        ("API Error: Request timeout", "network", "timeout"),
    ];
    for (text, class, kind) in rows {
        assert_eq!(key_of(classify(text)), (*class, *kind), "{text}");
    }
}

#[test]
fn recoverable_classes_and_keys_round_trip() {
    for (class, name, key, recoverable) in [
        (Class::Network, "network error", "network", true),
        (Class::ApiOutage, "API outage", "api_outage", true),
        (
            Class::UsageLimit { resets_at: None },
            "usage limit",
            "usage_limit",
            true,
        ),
        (Class::Permanent, "permanent", "permanent", false),
    ] {
        assert_eq!(class.name(), name);
        assert_eq!(class.key(), key);
        assert_eq!(class.is_recoverable(), recoverable);
        assert_eq!(Class::from_key(key), class);
    }
    assert_eq!(Class::from_key("nonsense"), Class::Permanent);
}

#[test]
fn a_usage_limit_carries_its_reset_time() {
    let f = classify("Claude AI usage limit reached|1765450800");
    assert_eq!(
        f.class,
        Class::UsageLimit {
            resets_at: Some(1765450800)
        }
    );
}

#[test]
fn reset_times_are_read() {
    assert_eq!(
        parse_reset("Claude AI usage limit reached|1765450800"),
        Some(1765450800)
    );
    assert_eq!(
        parse_reset("limit will reset at 2026-12-11T15:00:00Z"),
        Some(1797001200)
    );
    assert_eq!(parse_reset("resets 3pm"), None);
    assert_eq!(parse_reset("usage limit reached|17654508000"), None);
}

#[test]
fn error_line_is_the_matching_line() {
    assert_eq!(
        error_line("I stopped.\nAPI Error: 529 overloaded\nbye"),
        "API Error: 529 overloaded"
    );
    assert_eq!(error_line("\n  plain words \nmore"), "plain words");
    assert_eq!(error_line(&"x".repeat(300)).chars().count(), 200);
}

#[test]
fn codex_and_gemini_quota_lines_are_usage_limits() {
    for line in [
        "You\u{2019}ve hit your usage limit. Try again at 3:00 PM.",
        "You've hit your usage limit. Try again at 3:00 PM.",
        "You\u{2019}ve hit your usage limit for gpt-5. Switch to another model now, or try again later.",
        "Quota exceeded. Check your plan and billing details.",
        "You have exhausted your daily quota on this model.",
        "Usage limit reached for gemini-2.5-pro.",
        "reason: QUOTA_EXHAUSTED",
    ] {
        assert_eq!(key_of(classify(line)).0, "usage_limit", "{line}");
    }
}

#[test]
fn gemini_model_capacity_is_an_outage_not_a_usage_limit() {
    assert_eq!(
        key_of(classify("reason: MODEL_CAPACITY_EXHAUSTED")),
        ("api_outage", "overloaded")
    );
}
