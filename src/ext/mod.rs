//! External programs. Nothing outside this module spawns processes (docs/ARCHITECTURE.md,
//! "Conventions"); typed wrappers for `se`, `gh` and `git` sit on top of [`cmd::Cmd`], and
//! the review phase adds `claude`, the PR calls of `gh` and the PR checkout.

pub mod awake;
pub mod checkout;
pub mod claude;
pub mod claude_auth;
pub mod cmd;
pub mod fake;
pub mod gh;
pub mod gh_net;
pub mod gh_pr;
pub mod git;
pub mod picker;
pub mod plain;
pub mod se;
pub mod se_agent;
pub mod se_workspace;

pub use cmd::{Cmd, CmdOutput, CmdSpec, Detached, SystemCmd};
pub use fake::FakeCmd;
