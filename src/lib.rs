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
pub mod load;
pub mod logging;
pub mod maintenance;
pub mod mcp;
pub mod phone;
pub mod plan;
pub mod review;
pub mod selfupdate;
pub mod serve;
pub mod service;
pub mod stats;
pub mod store;
pub mod usage;
pub mod usage_gates;
pub mod worklog;

#[cfg(test)]
mod contract_tests;
