//! The sensitive-file globs of the auto-merge gate (docs/BEHAVIOR.md, A.2.6).
//!
//! Glob to regex: `**/` is `(?:.*/)?`, `**` and `*` are `.*` (so `*` crosses `/`), `?` is
//! `.`, everything else is literal. A path is sensitive when a pattern matches its full
//! text or its basename. Matching is case-sensitive.

use std::sync::OnceLock;

use regex::Regex;

pub const SENSITIVE_PATTERNS: [&str; 14] = [
    "**/migrations/**",
    "*migration*",
    ".github/**",
    "*.lock",
    "package-lock.json",
    "pnpm-lock.yaml",
    "uv.lock",
    "Cargo.lock",
    "Podfile.lock",
    "gradle/libs.versions.toml",
    ".env*",
    "*secret*",
    "*.pem",
    "*.key",
];

/// A pattern as an anchored regex.
pub fn glob_regex(pattern: &str) -> Regex {
    let mut out = String::from(r"\A");
    let mut rest = pattern;
    while let Some(c) = rest.chars().next() {
        if let Some(r) = rest.strip_prefix("**/") {
            out.push_str("(?:.*/)?");
            rest = r;
        } else if let Some(r) = rest.strip_prefix("**") {
            out.push_str(".*");
            rest = r;
        } else {
            match c {
                '*' => out.push_str(".*"),
                '?' => out.push('.'),
                other => out.push_str(&regex::escape(&other.to_string())),
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    out.push_str(r"\z");
    Regex::new(&out).expect("an escaped glob is a valid regex")
}

fn compiled() -> &'static [Regex] {
    static RES: OnceLock<Vec<Regex>> = OnceLock::new();
    RES.get_or_init(|| SENSITIVE_PATTERNS.iter().map(|p| glob_regex(p)).collect())
}

/// The paths that match a sensitive pattern, in order.
pub fn sensitive(paths: &[String]) -> Vec<String> {
    let res = compiled();
    paths
        .iter()
        .filter(|p| {
            let base = p.rsplit('/').next().unwrap_or(p);
            res.iter().any(|r| r.is_match(p) || r.is_match(base))
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(paths: &[&str]) -> Vec<String> {
        let owned: Vec<String> = paths.iter().map(|s| s.to_string()).collect();
        sensitive(&owned)
    }

    #[test]
    fn star_crosses_slashes() {
        assert!(glob_regex("*.lock").is_match("a/b/c/yarn.lock"));
        assert!(glob_regex("*migration*").is_match("src/db/migration_notes/readme.md"));
        assert!(glob_regex("a*z").is_match("a/b/z"));
    }

    #[test]
    fn double_star_slash_is_optional() {
        let r = glob_regex("**/migrations/**");
        assert!(r.is_match("migrations/001.sql"));
        assert!(r.is_match("db/deep/migrations/001.sql"));
        assert!(!r.is_match("db/migrationsx/001.sql"));
    }

    #[test]
    fn question_mark_and_literals() {
        let r = glob_regex("a?c.toml");
        assert!(r.is_match("abc.toml"));
        assert!(!r.is_match("abcXtoml"));
        assert!(!r.is_match("abbc.toml"));
    }

    #[test]
    fn matches_are_anchored_on_the_whole_path() {
        assert!(!glob_regex("Cargo.lock").is_match("sub/Cargo.lock"));
        assert!(!glob_regex("Cargo.lock").is_match("Cargo.locks"));
    }

    #[test]
    fn basename_also_counts() {
        assert_eq!(
            hits(&[
                "sub/dir/Cargo.lock",
                "pkg/.env.local",
                "x/package-lock.json"
            ]),
            [
                "sub/dir/Cargo.lock",
                "pkg/.env.local",
                "x/package-lock.json"
            ]
        );
    }

    #[test]
    fn the_listed_patterns_catch_their_files() {
        assert_eq!(
            hits(&[
                ".github/workflows/ci.yml",
                "gradle/libs.versions.toml",
                "certs/server.pem",
                "keys/id.key",
                "config/my_secret_file.txt",
                "uv.lock",
                "pnpm-lock.yaml",
                "Podfile.lock",
            ])
            .len(),
            8
        );
    }

    #[test]
    fn ordinary_files_pass_and_matching_is_case_sensitive() {
        assert!(hits(&["src/main.rs", "README.md", "docs/guide.md"]).is_empty());
        assert!(hits(&["config/SECRET.txt", "X.LOCK"]).is_empty());
        assert!(hits(&["x/.github/y"]).is_empty());
    }
}
