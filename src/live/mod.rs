//! Live updates: the `/ws` hub and the history tail that feeds it (docs/BEHAVIOR.md, B.2.5
//! and A.3.2).

pub mod tail;
pub mod ws;

pub use tail::Tail;
pub use ws::{Hub, origin_allowed};
