//! A project's worker launcher: which program starts and watches its workers
//! (docs/BEHAVIOR.md, B.1.9). Only the setting exists so far; nothing routes on it yet.

use super::Invalid;
use super::pyrepr::{repr_list, repr_str};

/// super.engineering, the default.
pub const SE: &str = "se";
/// Orca.
pub const ORCA: &str = "orca";
/// Every launcher a project can name.
pub const LAUNCHERS: [&str; 2] = [SE, ORCA];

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
