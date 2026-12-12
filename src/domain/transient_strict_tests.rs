use super::*;

#[test]
fn strict_ignores_prose() {
    assert_eq!(
        classify_strict("Blocked: tests failed after a timeout").class,
        Class::Permanent
    );
    assert_eq!(
        classify_strict("the API was slow, so I stopped").class,
        Class::Permanent
    );
    assert_eq!(
        classify_strict("fixed line 429 in src/x.rs").class,
        Class::Permanent
    );
    // a marker inside a sentence is prose, not a machine line
    for prose in [
        "Blocked: repeated API errors from the staging DB (connection refused); needs a human",
        "I hit an API error while testing, so I stopped",
        "The agent printed `API Error: Connection error.` in its log, which I could not fix",
        "staging answered HTTP 503; needs a human",
        "the proxy said error connecting to the db; needs a human",
        "it returned 429 Too Many Requests twice, so I stopped",
        "Blocked: the build could not resolve host registry.example; needs a human",
        "- the build could not resolve host registry.example, so I stopped",
    ] {
        assert_eq!(classify_strict(prose).class, Class::Permanent, "{prose}");
    }
    for line in [
        "HTTP 503",
        "  API Error: 529 overloaded",
        "429 Too Many Requests",
        "Claude usage limit reached",
        "error connecting to api.github.com",
        "could not resolve host: github.com",
        "fatal: unable to access 'x': Could not resolve host: github.com",
        // a markdown prefix and a timestamp do not hide a real error line
        "- API Error: Connection error.",
        "> HTTP 503",
        "`API Error: 529 overloaded",
        "2026-12-11T10:00:00Z API Error: Connection error.",
        "- 2026-12-11T10:00:00Z could not resolve host: github.com",
        // a tool's error code, or a quoted curl error, between the anchor and the marker
        "curl: (6) Could not resolve host: github.com",
        "Blocked: curl: (6) Could not resolve host: github.com",
        "[6] Couldn't resolve host name (Could not resolve host: index.crates.io)",
        "error: [6] Couldn't resolve host name (Could not resolve host: index.crates.io)",
    ] {
        assert!(classify_strict(line).class.is_recoverable(), "{line}");
    }
    assert_eq!(
        classify_strict("curl: (6) Could not resolve host: github.com").kind,
        "dns"
    );
    // a prose line next to a machine line: only the machine line is classified
    assert_eq!(
        classify_strict("tests failed, stopping\nAPI Error: Connection error.").class,
        Class::Network
    );
    assert_eq!(
        classify_strict("Blocked.\nAPI Error: Connection error.\nWill retry").class,
        Class::Network
    );
}

#[test]
fn strict_keeps_prefixed_machine_lines() {
    // a marker right after a `: ` or `; ` separator still opens a machine line
    let git_rpc = "error: RPC failed; HTTP 503 curl 22 The requested URL returned error: 503";
    assert_eq!(classify_strict(git_rpc).class, Class::ApiOutage);
    assert_eq!(classify_strict(git_rpc).kind, "server");
    let push = "git push: fatal: unable to access 'https://example.com/r.git/': \
                Failed to connect to example.com port 443 after 75001 ms: Couldn't connect to server";
    assert!(classify_strict(push).class.is_recoverable());
    assert_eq!(
        classify_strict("Error: API Error: 529 overloaded").class,
        Class::ApiOutage
    );
    assert!(
        classify_strict("Blocked: error connecting to api.github.com")
            .class
            .is_recoverable()
    );
    assert_eq!(
        classify_strict("worker stopped.\nerror: RPC failed; HTTP 502 curl 22").class,
        Class::ApiOutage
    );
}

#[test]
fn strict_keeps_a_marker_that_opens_a_clause_after_a_separator() {
    // Known limit: the `: ` / `; ` anchor cannot tell `error: RPC failed; HTTP 503` from prose
    // that opens a clause with the same marker, so these lines count (docs/BEHAVIOR.md, A.4).
    let root_cause = "Root cause: HTTP 503 from the staging DB; needs a human";
    assert_eq!(classify_strict(root_cause).class, Class::ApiOutage);
    assert_eq!(classify_strict(root_cause).kind, "server");
    let tried = "Tried twice; API error from staging (connection refused), needs a human";
    assert_eq!(classify_strict(tried).class, Class::Network);
}

#[test]
fn strict_error_code_only_before_dns() {
    // a numbered list after a colon is prose: the tool error code is allowed only before
    // `could not resolve host` (curl's `(6) `, cargo's `[6] `), not before every marker
    for prose in [
        "Blocked: two issues: (1) HTTP 503 from staging, needs a human",
        "Blocked: two issues: (1) API Error from staging, needs a human",
        "Blocked: two issues: [2] 429 Too Many Requests from GitHub, so I stopped",
        "two issues: (1) error connecting to the db, needs a human",
        "two issues: (2) fatal: unable to access the repo, needs a human",
    ] {
        assert_eq!(classify_strict(prose).class, Class::Permanent, "{prose}");
    }
    // the same markers with no number in between still open a machine line
    assert_eq!(
        classify_strict("Blocked: HTTP 503 from staging").class,
        Class::ApiOutage
    );
    assert_eq!(
        classify_strict("Blocked: two issues: (1) Could not resolve host: github.com").kind,
        "dns"
    );
}
