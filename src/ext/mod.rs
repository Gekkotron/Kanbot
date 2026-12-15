//! External programs. Nothing outside this module spawns processes (docs/ARCHITECTURE.md,
//! "Conventions"); typed wrappers for `se`, `gh` and `git` sit on top of [`cmd::Cmd`], and
//! the review phase adds `claude`, the PR calls of `gh` and the PR checkout. [`load`] reads
//! the machine's load, which needs no process but is faked the same way; [`usage`] reads the
//! Claude subscription usage through `security` and `curl`.

pub mod agent;
pub mod awake;
pub mod chat_api;
pub mod chat_api_http;
pub mod checkout;
pub mod claude;
pub mod claude_auth;
pub mod claude_usage;
pub mod cmd;
pub mod codex;
pub mod error_text;
pub mod fake;
pub mod gemini;
pub mod gh;
pub mod gh_actions;
pub mod gh_net;
pub mod gh_pr;
pub mod git;
pub mod launcher;
pub mod load;
pub mod no_secrets;
pub mod orca;
pub mod orca_errors;
pub mod orca_launcher;
pub mod orca_parse;
pub mod picker;
pub mod plain;
pub mod remote_tools;
pub mod se;
pub mod se_agent;
pub mod se_errors;
pub mod se_launch;
pub mod se_launcher;
pub mod se_screen;
pub mod se_workspace;
pub mod usage;
pub mod usage_codex;
pub mod usage_gemini;

pub use cmd::{Cmd, CmdOutput, CmdSpec, Detached, SystemCmd};
pub use fake::FakeCmd;
