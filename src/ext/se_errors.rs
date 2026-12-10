//! What a failed `se` call's error text says: a refusal, a passing hiccup, an outage of
//! super.engineering itself, or a timeout. Re-exported from [`super::se`].

/// Whether a failed `se` call says that `se` itself refuses or is unavailable (text with
/// `forbidden`, `permission` or `unavailable`), as opposed to one card's start failing: no
/// card can start until that is fixed. Not the exit code: `se` exits 3 for a refusal and
/// for a conflict (a worktree name that already exists) alike.
pub fn is_refusal(error: &str) -> bool {
    let low = error.to_lowercase();
    ["forbidden", "permission", "unavailable"]
        .iter()
        .any(|w| low.contains(w))
}

/// Whether a failed `se` call is a passing hiccup worth trying again: the app's socket or
/// instance check failed, the connection broke, or the call timed out. Not a refusal of the
/// work itself (dirty, unpushed, not found).
pub fn is_transient(error: &str) -> bool {
    let low = error.to_lowercase();
    [
        "could not configure socket",
        "could not verify app instance",
        "connection refused",
        "connection reset",
        "broken pipe",
        "timed out",
    ]
    .iter()
    .any(|w| low.contains(w))
}

/// Whether a failed `se` call may mean that super.engineering itself stopped answering (a
/// transient transport error, or `se` not runnable), so every later call this pass would fail
/// the same way. Only `se` errors count: a `gh` timeout says nothing about `se`. A timeout can
/// also come from one hung agent, so callers confirm the outage with
/// [`super::se::Se::still_down`].
pub fn is_unreachable(error: &str) -> bool {
    error.starts_with("se not runnable") || (error.starts_with("se ") && is_transient(error))
}

/// Whether a failed `se` call ran out of time. Such a call may have done its work before it
/// was killed (a launch may have started the agent), so it is not simply run again.
pub fn is_timeout(error: &str) -> bool {
    error.to_lowercase().contains("timed out")
}
