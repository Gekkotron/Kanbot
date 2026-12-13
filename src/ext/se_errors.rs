//! What a failed `se` call's error text says: a refusal, a passing hiccup, an outage of
//! super.engineering itself, or a timeout. Re-exported from [`super::se`]. They classify
//! every launcher's errors: a text starting with `orca ` goes to [`super::orca_errors`].

use super::orca_errors;
use crate::domain::transient::{Class, classify};

/// Whether a failed `se` call says that `se` itself refuses or is unavailable (text with
/// `forbidden`, `permission` or `unavailable`), as opposed to one card's start failing: no
/// card can start until that is fixed. Not the exit code: `se` exits 3 for a refusal and
/// for a conflict (a worktree name that already exists) alike.
pub fn is_refusal(error: &str) -> bool {
    if orca_errors::is_orca(error) {
        return orca_errors::is_refusal(error);
    }
    let low = error.to_lowercase();
    ["forbidden", "permission", "unavailable"]
        .iter()
        .any(|w| low.contains(w))
}

/// Whether a failed `se` call is a passing hiccup worth trying again: it delegates to
/// [`crate::domain::transient::classify`] and is true for a `Network` or `ApiOutage` class
/// (the app's socket or instance check failed, the connection broke, a timeout). Not a refusal
/// of the work itself (dirty, unpushed, not found).
pub fn is_transient(error: &str) -> bool {
    if orca_errors::is_orca(error) {
        return orca_errors::is_transient(error);
    }
    matches!(classify(error).class, Class::Network | Class::ApiOutage)
}

/// Whether a failed `se` call may mean that super.engineering itself stopped answering (a
/// transient transport error, or `se` not runnable), so every later call this pass would fail
/// the same way. Only `se` errors count: a `gh` timeout says nothing about `se`. A timeout can
/// also come from one hung agent, so callers confirm the outage with
/// [`super::se::Se::still_down`].
pub fn is_unreachable(error: &str) -> bool {
    if orca_errors::is_orca(error) {
        return orca_errors::is_unreachable(error);
    }
    error.starts_with("se not runnable") || (error.starts_with("se ") && is_transient(error))
}

/// The text [`super::se::Se`] writes when Kanbot killed `se` at its timeout.
pub(super) const KILLED: &str = "(signal): timed out";

/// Whether Kanbot killed a `se` call at its timeout. Such a call may have done its work
/// before it was killed (a launch may have started the agent), so it is not simply run
/// again. A `timed out` in `se`'s own error text (`connection timed out` reaching the app)
/// is not one: `se` started nothing, and [`is_transient`] retries it.
pub fn is_timeout(error: &str) -> bool {
    if orca_errors::is_orca(error) {
        return orca_errors::is_timeout(error);
    }
    error.starts_with("se ") && error.ends_with(KILLED)
}
