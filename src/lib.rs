//! Kanbot: a kanban board for people who work with coding agents. See
//! docs/ARCHITECTURE.md for the layout and docs/BEHAVIOR.md for the compatibility
//! contract.

pub mod api;
pub mod autopilot;
pub mod config;
pub mod domain;
pub mod ext;
pub mod hooks;
pub mod live;
pub mod maintenance;
pub mod mcp;
<<<<<<< HEAD
pub mod review;
=======
pub mod plan;
>>>>>>> b0e71e6 (feat(plan): parser, import, candidate scan and PLAN.md/CLAUDE.md setup)
pub mod serve;
pub mod stats;
pub mod store;
