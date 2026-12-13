//! A project's worker launcher: which program starts and watches its workers
//! (docs/BEHAVIOR.md, B.1.9; the autopilot routes on it, A.1.6).

use super::Invalid;
use super::pyrepr::{repr_list, repr_str};

/// super.engineering, the default.
pub const SE: &str = "se";
/// Orca.
pub const ORCA: &str = "orca";
/// Every launcher a project can name.
pub const LAUNCHERS: [&str; 2] = [SE, ORCA];

/// The launcher's name in messages: `super.engineering` or `Orca`. Anything but `orca`
/// is super.engineering, the default.
pub fn display(launcher: &str) -> &'static str {
    if launcher == ORCA {
        "Orca"
    } else {
        "super.engineering"
    }
}

/// `launcher` as one of [`LAUNCHERS`]: an unknown value is [`SE`], the default.
pub fn known(launcher: &str) -> &'static str {
    parse_launcher(launcher).unwrap_or(SE)
}

/// A launcher name, exact match, no normalization.
pub fn parse_launcher(value: &str) -> Result<&'static str, Invalid> {
    LAUNCHERS
        .iter()
        .find(|l| **l == value)
        .copied()
        .ok_or_else(|| {
            Invalid(format!(
                "launcher must be one of {}, got {}",
                repr_list(&LAUNCHERS),
                repr_str(value)
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_in_messages_and_unknown_values_are_se() {
        assert_eq!(display(SE), "super.engineering");
        assert_eq!(display(ORCA), "Orca");
        assert_eq!(display("other"), "super.engineering");
        assert_eq!(known("orca"), ORCA);
        assert_eq!(known(""), SE);
        assert_eq!(known("Orca"), SE);
    }

    #[test]
    fn only_se_and_orca_are_launchers() {
        assert_eq!(parse_launcher("se"), Ok("se"));
        assert_eq!(parse_launcher("orca"), Ok("orca"));
        for bad in ["", "Orca", " se", "codex"] {
            let e = parse_launcher(bad).unwrap_err();
            assert!(
                e.0.starts_with("launcher must be one of ['se', 'orca'], got "),
                "{e}"
            );
        }
    }
}
