//! A project's GitHub account (docs/BEHAVIOR.md, B.1.9): the login its workers push as and
//! the board reads its PRs and reviews as. Unset, the board's `KANBAN_GH_USER` applies.

use super::Invalid;
use super::pyrepr::repr_str;

/// A GitHub login: letters, digits, single inner dashes and inner underscores (Enterprise
/// Managed User logins end in `_<shortcode>`), at most 39 characters. Checked strictly
/// because the worker brief splices it into `$(gh auth token --user <login>)`: none of these
/// characters means anything to the shell, and the first one is never a dash (a flag).
pub fn valid_login(value: &str) -> bool {
    let edge = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    value.len() <= 39
        && edge(value.chars().next())
        && edge(value.chars().last())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !value.contains("--")
}

/// A project's `gh_user` as stored: `None` for blank (the board default), the trimmed login
/// otherwise; anything that is not a GitHub login is refused.
pub fn parse_gh_user(value: &str) -> Result<Option<String>, Invalid> {
    let v = value.trim();
    if v.is_empty() {
        return Ok(None);
    }
    if valid_login(v) {
        Ok(Some(v.to_string()))
    } else {
        Err(Invalid(format!(
            "gh_user must be a GitHub login (letters, digits, single dashes and underscores, \
             at most 39), got {}",
            repr_str(value)
        )))
    }
}

/// The account a project's cards use: its own, else the board's default.
pub fn effective(project: Option<&str>, default: Option<&str>) -> Option<String> {
    project
        .filter(|p| !p.trim().is_empty())
        .or(default)
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logins_are_letters_digits_single_inner_dashes_and_underscores() {
        for ok in [
            "bot",
            "Gekko-tron",
            "a1",
            "jdoe_acme",
            "j-doe_acme",
            "x".repeat(39).as_str(),
        ] {
            assert!(valid_login(ok), "{ok}");
        }
        for bad in [
            "",
            "-bot",
            "bot-",
            "a--b",
            "bot name",
            "bot;rm",
            "$(id)",
            "b`x`",
            "bot/x",
            "_bot",
            "bot_",
            "bot\\x",
            "bot'x",
            "bot\"x",
            "x".repeat(40).as_str(),
        ] {
            assert!(!valid_login(bad), "{bad}");
        }
    }

    #[test]
    fn blank_clears_and_a_login_is_trimmed() {
        assert_eq!(parse_gh_user(""), Ok(None));
        assert_eq!(parse_gh_user("  "), Ok(None));
        assert_eq!(parse_gh_user(" bot "), Ok(Some("bot".into())));
    }

    #[test]
    fn a_non_login_is_refused_with_its_value() {
        let e = parse_gh_user("a b").unwrap_err();
        assert!(e.0.starts_with("gh_user must be a GitHub login"), "{e}");
        assert!(e.0.ends_with("got 'a b'"), "{e}");
    }

    #[test]
    fn the_project_account_wins_over_the_board_default() {
        assert_eq!(effective(Some("p"), Some("d")).as_deref(), Some("p"));
        assert_eq!(effective(None, Some("d")).as_deref(), Some("d"));
        assert_eq!(effective(Some(" "), Some("d")).as_deref(), Some("d"));
        assert_eq!(effective(Some("p"), None).as_deref(), Some("p"));
        assert_eq!(effective(None, None), None);
    }
}
