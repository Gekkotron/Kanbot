//! External programs. Nothing outside this module spawns processes (docs/ARCHITECTURE.md,
//! "Conventions"); typed wrappers for `se`, `gh` and `git` sit on top of [`cmd::Cmd`], and
//! the `claude` wrapper comes with the review phase.

pub mod cmd;
pub mod fake;
pub mod gh;
pub mod git;
pub mod se;

pub use cmd::{Cmd, CmdOutput, CmdSpec, Detached, SystemCmd};
pub use fake::FakeCmd;
