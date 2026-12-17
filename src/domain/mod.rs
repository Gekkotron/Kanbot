//! Pure domain values: no I/O. One `parse_*` function per value, used by REST and MCP
//! alike, so every error text exists once (docs/BEHAVIOR.md, B.1.4).

pub mod actor;
pub mod agent;
pub mod ci;
pub mod comment_route;
pub mod followup;
pub mod gh_account;
pub mod glob;
pub mod idle_nudge;
pub mod ids;
pub mod launcher;
pub mod links;
pub mod model_id;
pub mod policy;
pub mod priority;
pub mod provider;
pub mod pyrepr;
pub mod question;
pub mod retry;
pub mod review_settings;
pub mod review_usage;
pub mod runner;
pub mod settings;
pub mod status;
pub mod stopped;
pub mod time;
pub mod transient;
pub mod usage;
pub mod usage_parse;
pub mod worker;
pub mod worker_settings;
pub mod zone;

/// A value a caller sent that the domain refuses. The message is the client-facing text
/// (it ends up in `{"detail": ...}` or an MCP `error`), so its wording is part of the
/// contract.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Invalid(pub String);

impl Invalid {
    pub fn new(msg: impl Into<String>) -> Self {
        Invalid(msg.into())
    }
}
