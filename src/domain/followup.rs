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
    /// `[sev] file[:line] — summary`, as the review comments list it. A blank file is a
    /// finding about the whole PR: `[sev] (whole PR) — summary`.
    pub fn text(&self) -> String {
        let place = if self.file.trim().is_empty() {
            "(whole PR)".to_string()
        } else {
            let at = self.line.map(|l| format!(":{l}")).unwrap_or_default();
            format!("{}{at}", self.file.trim())
        };
        format!(
            "[{}] {place} — {}",
            self.severity.trim(),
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

/// The PR URL without the one trailing slash the review runner accepts.
pub fn canonical_pr_url(url: &str) -> &str {
    url.strip_suffix('/').unwrap_or(url)
}

/// The number of a `https://github.com/<owner>/<repo>/pull/<n>` URL (a trailing slash allowed).
pub fn pr_number(url: &str) -> Option<i64> {
    let rest = canonical_pr_url(url).strip_prefix("https://github.com/")?;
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
        if self.findings.iter().all(|f| f.summary.trim().is_empty()) {
            return Err(Invalid::new("every finding needs a summary"));
        }
        Ok(n)
    }

    /// The request as it is filed: the PR URL in canonical form, and only the findings that
    /// have a summary (a blank summary is skipped; a blank file is a PR-wide finding).
    pub fn filed(&self) -> FollowUp {
        FollowUp {
            pr_url: canonical_pr_url(&self.pr_url).to_string(),
            findings: self
                .findings
                .iter()
                .filter(|f| !f.summary.trim().is_empty())
                .cloned()
                .collect(),
        }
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
    fn the_pr_number_accepts_one_trailing_slash() {
        assert_eq!(pr_number("https://github.com/o/r/pull/7/"), Some(7));
        assert_eq!(pr_number("https://github.com/o/r/pull/7//"), None);
        assert_eq!(
            canonical_pr_url("https://github.com/o/r/pull/7/"),
            "https://github.com/o/r/pull/7"
        );
        assert_eq!(
            canonical_pr_url("https://github.com/o/r/pull/7"),
            "https://github.com/o/r/pull/7"
        );
    }

    #[test]
    fn a_request_needs_a_pr_url_and_a_finding_with_a_summary() {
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
        let blank = follow_up(vec![finding("nit", "a.rs", None, " ")]);
        assert_eq!(
            blank.check(),
            Err(Invalid::new("every finding needs a summary"))
        );
    }

    #[test]
    fn a_blank_file_is_a_pr_wide_finding_and_is_accepted() {
        let whole = follow_up(vec![finding("nit", "  ", Some(9), "docs typo")]);
        assert_eq!(whole.check(), Ok(72));
        assert_eq!(
            whole.description(72, "T-522").lines().last(),
            Some("Fix the real defects, each with a test; answer the others in a comment.")
        );
        assert!(
            whole
                .description(72, "T-522")
                .contains("- [nit] (whole PR) — docs typo")
        );
    }

    #[test]
    fn a_finding_without_a_summary_is_skipped_and_the_others_are_filed() {
        let req = FollowUp {
            pr_url: "https://github.com/o/r/pull/72/".into(),
            findings: vec![
                finding("nit", "a.rs", None, "  "),
                finding("nit", "", None, "kept"),
                finding("important", "b.rs", Some(2), "also kept"),
            ],
        };
        assert_eq!(req.check(), Ok(72));
        let filed = req.filed();
        assert_eq!(filed.pr_url, "https://github.com/o/r/pull/72");
        assert_eq!(
            filed.findings,
            vec![
                finding("nit", "", None, "kept"),
                finding("important", "b.rs", Some(2), "also kept"),
            ]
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
