//! What a failed `orca` call's error text says. [`super::orca::Orca`] writes every failure as
//! `orca <a> <b> failed (<exit>): [<code>] <message>`, with Orca's own error code in brackets
//! when its JSON answer carried one, `orca <a> <b> failed (signal): timed out` when Kanbot
//! killed it, and `orca not runnable (…)` when it could not be started. The shared
//! classifiers ([`super::se_errors`]) hand every text starting with `orca ` to the functions
//! here, which decide on the code rather than on Orca's prose: Orca's
//! `runtime_unavailable` (the app is not running) holds the word `unavailable`, which `se`'s
//! refusal test would read as a refusal.

use crate::domain::transient::{Class, classify};

use super::se_errors::KILLED;

/// Codes that say the Orca runtime did not answer (Orca 1.4.305): the app is closed or
/// restarting, its socket broke, or no reply came in time. Every later call this pass would
/// fail the same way.
const UNREACHABLE: &[&str] = &[
    "runtime_unavailable",
    "runtime_timeout",
    "remote_runtime_unavailable",
    "invalid_runtime_response",
];

/// Kanbot's own code, not Orca's: a call made before `agent launch` (the worktree's agent
/// list, the listing and closing of the old agent's terminal) timed out, so no agent was
/// launched ([`not_launched`]).
const NOT_LAUNCHED: &str = "launch_not_started";

/// Codes worth trying again later that do not mean Orca is down: a removal still running
/// on the host after the CLI stopped waiting, a launch whose preparation timed out.
const PASSING: &[&str] = &["worktree_removal_in_progress", NOT_LAUNCHED];

/// Codes that say Orca refuses the work for every card, until a person fixes it: no access
/// to its socket, a runtime too old for the call, a sign-in or confirmation it wants. Some
/// come from the CLI process rather than the runtime (Orca 1.4.305, under
/// `app.asar.unpacked/out/cli`): `runtime_access_denied` on `EPERM`/`EACCES` reaching the
/// socket (`runtime/connection/runtime-access-denied.js`), `authentication_required` and
/// `confirmation_required` from commands that want a sign-in or `--yes`.
const REFUSAL: &[&str] = &[
    "runtime_access_denied",
    "incompatible_runtime",
    "unsupported_capability",
    "capability_unsupported",
    "authentication_required",
    "confirmation_required",
];

/// Codes that say a request may have done its work though no reply came: it is not simply
/// run again, like a call Kanbot killed (`super::orca::Orca::failure` adds ` (not sent)`
/// when Orca says the request never left, and ` (sent)` when it did).
const LOST: &[&str] = &[
    "runtime_timeout",
    "operation_unknown",
    "agent_session_operation_unknown",
];

/// The parts of an Orca failure text, `None` for any other text.
struct OrcaError<'a> {
    /// Orca's error code, when the answer had one.
    code: Option<&'a str>,
    /// What follows `failed (…): `.
    detail: &'a str,
}

fn parse(error: &str) -> Option<OrcaError<'_>> {
    let rest = error.strip_prefix("orca ")?;
    let detail = rest.split_once("): ").map_or("", |(_, d)| d);
    let code = detail
        .strip_prefix('[')
        .and_then(|d| d.split_once(']'))
        .map(|(c, _)| c);
    Some(OrcaError { code, detail })
}

/// Whether `error` is an `orca` failure text at all.
pub fn is_orca(error: &str) -> bool {
    error.starts_with("orca ")
}

/// Orca's error code in `error`, e.g. `runtime_unavailable`.
pub fn code(error: &str) -> Option<&str> {
    parse(error)?.code
}

/// The operation id Orca put in a lost launch's error (`error.data.operationId`, written by
/// `Orca::failure` as ` (operation <id>)`): `--retry-launch <id>` replays that launch.
pub fn operation_id(error: &str) -> Option<&str> {
    if !is_orca(error) {
        return None;
    }
    let (_, rest) = error.rsplit_once(" (operation ")?;
    rest.split_once(')').map(|(id, _)| id)
}

/// Whether an `orca` failure says that Orca refuses the work for every card.
pub fn is_refusal(error: &str) -> bool {
    code(error).is_some_and(|c| REFUSAL.contains(&c))
}

/// Whether an `orca` failure is a passing hiccup worth trying again: the runtime did not
/// answer, or a code-less text the shared classifier calls a network error or an outage.
pub fn is_transient(error: &str) -> bool {
    let Some(e) = parse(error) else { return false };
    match e.code {
        Some(c) => UNREACHABLE.contains(&c) || PASSING.contains(&c),
        None => network(e.detail),
    }
}

fn network(detail: &str) -> bool {
    matches!(classify(detail).class, Class::Network | Class::ApiOutage)
}

/// Whether an `orca` failure may mean that Orca itself stopped answering.
pub fn is_unreachable(error: &str) -> bool {
    if error.starts_with("orca not runnable") {
        return true;
    }
    match parse(error) {
        Some(OrcaError {
            code: Some(NOT_LAUNCHED),
            detail,
        }) => is_unreachable(inner(detail)),
        Some(OrcaError { code: Some(c), .. }) => UNREACHABLE.contains(&c),
        Some(e) => network(e.detail),
        None => false,
    }
}

/// The failure of a call made before `agent launch`. A timeout of it is no lost launch,
/// since no launch was attempted: it becomes a [`NOT_LAUNCHED`] failure, which is transient
/// (tried again) and never [`is_timeout`], and which keeps whether Orca is unreachable.
/// Any other failure is returned unchanged.
pub fn not_launched(error: String) -> String {
    if !is_timeout(&error) {
        return error;
    }
    format!("orca launch failed (not launched): [{NOT_LAUNCHED}] {error}")
}

/// The wrapped failure in a [`NOT_LAUNCHED`] failure's detail.
fn inner(detail: &str) -> &str {
    detail
        .strip_prefix(&format!("[{NOT_LAUNCHED}] "))
        .unwrap_or(detail)
}

/// Whether an `orca` call may have done its work without saying so: Kanbot killed it at its
/// timeout, or its reply was lost after the request left (a [`LOST`] code not marked `(not
/// sent)`, or `runtime_unavailable` marked `(sent)`).
pub fn is_timeout(error: &str) -> bool {
    if code(error) == Some(NOT_LAUNCHED) {
        return false;
    }
    if is_orca(error) && error.ends_with(KILLED) {
        return true;
    }
    match code(error) {
        Some(c) if LOST.contains(&c) => !error.ends_with(" (not sent)"),
        Some("runtime_unavailable") => error.ends_with(" (sent)"),
        _ => false,
    }
}

#[cfg(test)]
#[path = "orca_errors_tests.rs"]
mod tests;
