//! Plan files: the loose Markdown parser, the one-shot import into a project, the scan for
//! candidate files and the PLAN.md / CLAUDE.md setup (docs/BEHAVIOR.md, B.2.4 and B.4).

pub mod import;
pub mod parse;
pub mod scan;
pub mod setup;

/// Files that hold agent instructions, not a plan (compared in lower case).
pub const NOT_PLAN_FILES: [&str; 2] = ["claude.md", "agents.md"];
