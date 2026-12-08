//! Worker agent status constants (docs/BEHAVIOR.md, B.1.4).

pub const AGENT_STATES: [&str; 6] = ["working", "question", "approval", "idle", "gone", "unknown"];
pub const AGENT_CI: [&str; 4] = ["none", "pending", "success", "failure"];
/// Longest `detail` kept on an agent status.
pub const AGENT_DETAIL_MAX: usize = 2000;
/// A question or approval older than this no longer counts in a project's `needs_me`.
pub const NEEDS_ME_STALE_SECONDS: i64 = 300;
