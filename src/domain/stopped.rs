//! A worker whose turn ended on an API error (docs/BEHAVIOR.md, A.1.4): its tab is idle,
//! but it stopped instead of finishing, and nothing restarts it. Pure: the sync decides
//! with these functions whether to resume it.

use super::transient::{Class, classify};

/// What the sync sends to a worker stopped by a transient error.
pub const RESUME_PROMPT: &str = "Your last turn ended on a transient API error. Continue from \
where you stopped: check git status first, then carry on with the task.";

/// What the sync sends to a worker whose card it blocked on a transient error and Kanbot
/// moved back to `status` (a label: `In progress` or `Analyst`).
pub fn block_resume_prompt(status: &str, error_line: &str) -> String {
    format!(
        "Your card was blocked on a transient error ({error_line}) and is back in {status}. \
Check git status first, then carry on with the task."
    )
}

/// The openings of a usage-limit line, as Claude Code writes them.
const USAGE_LINES: [&str; 4] = [
    "Claude AI usage limit reached",
    "Claude usage limit reached",
    "You've hit your",
    "You have hit your",
];

/// The line a stopped worker ended on: its first non-empty line, when it starts with
/// `API Error`, or when it is a usage-limit line (it classifies as a usage limit and starts
/// like one of [`USAGE_LINES`]).
pub fn stop_error(text: &str) -> Option<&str> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let usage = matches!(classify(line).class, Class::UsageLimit { .. })
        && USAGE_LINES.iter().any(|p| line.starts_with(p));
    (line.starts_with("API Error") || usage).then_some(line)
}

/// The kind of a transient API error, the ones worth a resume, from
/// [`super::transient::classify`] (a `Network` or `ApiOutage` class): `sleep` (the computer
/// went to sleep mid-response), `timeout`, `connection`, `dns`, `socket`, `overloaded`,
/// `server` (a 5xx) or `se` (super.engineering's app check).
/// `None` for anything else (a content filter, a bad request, a usage limit...): those
/// stay stopped until a person looks. The kind, not the whole line, keys the resume, since
/// a request id in the message would make every error look new.
pub fn transient_kind(error: &str) -> Option<&'static str> {
    let f = classify(error);
    matches!(f.class, Class::Network | Class::ApiOutage).then_some(f.kind)
}

/// The card comment after a resume.
pub fn resumed_comment(error: &str) -> String {
    format!("↻ resumed after: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_error_is_the_first_line_only() {
        assert_eq!(
            stop_error("\n API Error: Connection error.\nmore"),
            Some("API Error: Connection error.")
        );
        assert_eq!(stop_error("see the API Error below"), None);
        assert_eq!(stop_error(""), None);
    }

    #[test]
    fn a_usage_limit_line_is_a_stop_error() {
        for line in [
            "Claude AI usage limit reached|1796990400",
            "Claude usage limit reached. Your limit will reset at 3pm",
            "You've hit your limit · resets 3pm",
            "You have hit your session limit",
        ] {
            assert_eq!(stop_error(&format!("\n{line}\nmore")), Some(line), "{line}");
        }
        assert_eq!(stop_error("The usage limit reached a new high"), None);
        assert_eq!(stop_error("Done. You've hit your target."), None);
    }

    #[test]
    fn transient_errors_have_a_kind() {
        let cases = [
            (
                "API Error: Your computer went to sleep mid-response",
                "sleep",
            ),
            (
                r#"API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
                "overloaded",
            ),
            ("API Error: Connection error.", "connection"),
            (
                "API Error: Connection lost mid-response. The response above may be incomplete.",
                "connection",
            ),
            ("API Error: connection closed by peer", "connection"),
            ("API Error: Request timed out.", "timeout"),
            (
                r#"API Error: 500 {"type":"error","error":{"type":"api_error","message":"Internal server error"}}"#,
                "server",
            ),
            ("API Error: 503 upstream", "server"),
            ("API Error (502 Bad Gateway)", "server"),
        ];
        for (line, kind) in cases {
            assert_eq!(transient_kind(line), Some(kind), "{line}");
        }
    }

    #[test]
    fn other_errors_are_not_transient() {
        for line in [
            "API Error: Output blocked by content filtering policy",
            "API Error: Claude Code is unable to respond to this request, which appears to violate our Usage Policy",
            r#"API Error: 400 {"error":{"message":"prompt is too long: 5000 tokens"}}"#,
            "API Error: 401 authentication_error",
            "API Error: 5000 is not a status",
        ] {
            assert_eq!(transient_kind(line), None, "{line}");
        }
    }

    #[test]
    fn the_block_resume_prompt_names_the_error_and_the_column() {
        assert_eq!(
            block_resume_prompt("In progress", "API Error: Connection error."),
            "Your card was blocked on a transient error (API Error: Connection error.) and is \
back in In progress. Check git status first, then carry on with the task."
        );
    }

    #[test]
    fn the_resume_comment_names_the_error() {
        assert_eq!(
            resumed_comment("API Error: Connection error."),
            "↻ resumed after: API Error: Connection error."
        );
    }
}
