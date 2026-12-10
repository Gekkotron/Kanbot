//! The follow-up card of a pull request merged with review findings still open (T-561;
//! docs/BEHAVIOR.md, A.2.3): what the review runner posts to
//! `POST /api/tasks/{id}/review-followup`, and the card's title and text. Pure, no I/O.

use serde::{Deserialize, Serialize};

use super::Invalid;

/// One open finding, as the review verdict gave it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenFinding {
    pub severity: String,
    pub file: String,
    #[serde(default)]
    pub line: Option<i64>,
    pub summary: String,
}

impl OpenFinding {
    /// `[sev] file[:line] — summary`, as the review comments list it.
    pub fn text(&self) -> String {
        let at = self.line.map(|l| format!(":{l}")).unwrap_or_default();
        format!(
            "[{}] {}{at} — {}",
            self.severity.trim(),
            self.file.trim(),
            self.summary.trim()
        )
    }
}

/// The body of `POST /api/tasks/{id}/review-followup`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FollowUp {
    pub pr_url: String,
    pub findings: Vec<OpenFinding>,
}

/// The number of a `https://github.com/<owner>/<repo>/pull/<n>` URL.
pub fn pr_number(url: &str) -> Option<i64> {
    let rest = url.strip_prefix("https://github.com/")?;
    let parts: Vec<&str> = rest.split('/').collect();
    match parts.as_slice() {
        [owner, repo, "pull", n]
            if !owner.is_empty() && !repo.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) =>
        {
            n.parse().ok()
        }
        _ => None,
    }
}

impl FollowUp {
    /// The PR number, or why the request is refused.
    pub fn check(&self) -> Result<i64, Invalid> {
        let n = pr_number(&self.pr_url).ok_or_else(|| {
            Invalid::new("pr_url must be https://github.com/<owner>/<repo>/pull/<n>")
        })?;
        if self.findings.is_empty() {
            return Err(Invalid::new("findings must not be empty"));
        }
        if self
            .findings
            .iter()
            .any(|f| f.file.trim().is_empty() || f.summary.trim().is_empty())
        {
            return Err(Invalid::new("every finding needs a file and a summary"));
        }
        Ok(n)
    }

    /// `Review follow-up: N open finding(s) of PR #n (<parent>)`.
    pub fn title(&self, number: i64, parent: &str) -> String {
        let n = self.findings.len();
        let what = if n == 1 { "finding" } else { "findings" };
        format!("Review follow-up: {n} open {what} of PR #{number} ({parent})")
    }

    /// Where the findings come from, then one line each.
    pub fn description(&self, number: i64, parent: &str) -> String {
        let lines: Vec<String> = self
            .findings
            .iter()
            .map(|f| format!("- {}", f.text()))
            .collect();
        format!(
            "PR #{number} ({}) of {parent} was merged with these review findings still \
open:\n\n{}\n\nFix the real defects, each with a test; answer the others in a comment.",
            self.pr_url,
            lines.join("\n")
        )
    }
}

/// The acceptance of every follow-up card.
pub const ACCEPTANCE: &str =
    "Every finding above is fixed with a test, or answered with why it needs no change.";

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(sev: &str, file: &str, line: Option<i64>, summary: &str) -> OpenFinding {
        OpenFinding {
            severity: sev.into(),
            file: file.into(),
            line,
            summary: summary.into(),
        }
    }

    fn follow_up(findings: Vec<OpenFinding>) -> FollowUp {
        FollowUp {
            pr_url: "https://github.com/o/r/pull/72".into(),
            findings,
        }
    }

    #[test]
    fn the_pr_number_comes_from_a_github_pull_url_only() {
        assert_eq!(pr_number("https://github.com/o/r/pull/72"), Some(72));
        assert_eq!(pr_number("https://github.com/o/r/pull/72/files"), None);
        assert_eq!(pr_number("https://github.com/o/r/issues/72"), None);
        assert_eq!(pr_number("https://example.com/o/r/pull/72"), None);
        assert_eq!(pr_number("https://github.com/o/r/pull/x"), None);
        assert_eq!(pr_number("https://github.com//r/pull/1"), None);
    }

    #[test]
    fn a_request_needs_a_pr_url_and_findings_with_a_file_and_summary() {
        let ok = follow_up(vec![finding("nit", "a.rs", Some(3), "x")]);
        assert_eq!(ok.check(), Ok(72));
        let no_findings = follow_up(vec![]);
        assert_eq!(
            no_findings.check(),
            Err(Invalid::new("findings must not be empty"))
        );
        let bad_url = FollowUp {
            pr_url: "http://x".into(),
            ..ok.clone()
        };
        assert!(bad_url.check().is_err());
        let blank = follow_up(vec![finding("nit", " ", None, "x")]);
        assert_eq!(
            blank.check(),
            Err(Invalid::new("every finding needs a file and a summary"))
        );
    }

    #[test]
    fn title_and_description_name_the_pr_the_parent_and_each_finding() {
        let one = follow_up(vec![finding("nit", "a.rs", Some(3), "x")]);
        assert_eq!(
            one.title(72, "T-522"),
            "Review follow-up: 1 open finding of PR #72 (T-522)"
        );
        let two = follow_up(vec![
            finding("nit", "src/a.rs", Some(12), "leaks the token"),
            finding("nit", "src/b.rs", None, "retry lost"),
        ]);
        assert_eq!(
            two.title(72, "T-522"),
            "Review follow-up: 2 open findings of PR #72 (T-522)"
        );
        assert_eq!(
            two.description(72, "T-522"),
            "PR #72 (https://github.com/o/r/pull/72) of T-522 was merged with these review \
findings still open:\n\n- [nit] src/a.rs:12 — leaks the token\n- [nit] src/b.rs — retry \
lost\n\nFix the real defects, each with a test; answer the others in a comment."
        );
    }
}
