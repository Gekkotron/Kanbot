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

/// The openings of a usage-limit line, as Claude Code, Codex (both apostrophes) and Gemini
/// CLI write them.
const USAGE_LINES: [&str; 8] = [
    "Claude AI usage limit reached",
    "Claude usage limit reached",
    "You've hit your",
    "You have hit your",
    "You\u{2019}ve hit your",
    "Quota exceeded",
    "You have exhausted your",
    "Usage limit reached for",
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

/// How the card comment after a resume starts.
pub const RESUMED_PREFIX: &str = "↻ resumed after: ";

/// The card comment after a resume.
pub fn resumed_comment(error: &str) -> String {
    format!("{RESUMED_PREFIX}{error}")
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
    fn codex_and_gemini_usage_lines_stop() {
        for line in [
            "You\u{2019}ve hit your usage limit. Try again at 3:00 PM.",
            "You've hit your usage limit. Try again at 3:00 PM.",
            "You\u{2019}ve hit your usage limit. Upgrade to Plus to continue using Codex (https://chatgpt.com/explore/plus), or try again at 3:00 PM.",
            "You\u{2019}ve hit your usage limit for gpt-5. Switch to another model now, or try again later.",
            "Quota exceeded. Check your plan and billing details.",
            "You have exhausted your daily quota on this model.",
            "Usage limit reached for gemini-2.5-pro.",
        ] {
            assert_eq!(stop_error(&format!("\n{line}\nmore")), Some(line), "{line}");
            assert!(
                matches!(classify(line).class, Class::UsageLimit { .. }),
                "{line}"
            );
        }
        assert_eq!(stop_error("The daily quota on this model is fine"), None);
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
