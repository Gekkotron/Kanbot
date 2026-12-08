//! External programs. Nothing outside this module spawns processes (docs/ARCHITECTURE.md,
//! "Conventions"); wrappers for `se`, `gh`, `git` and `claude` come with the phases that
//! need them, all on top of [`cmd::Cmd`].

pub mod cmd;
pub mod fake;

pub use cmd::{Cmd, CmdOutput, CmdSpec, Detached, SystemCmd};
pub use fake::FakeCmd;
