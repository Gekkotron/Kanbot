//! Command-line interface. Each subcommand is filled in by a later delivery phase
//! (see docs/ARCHITECTURE.md, "Delivery").

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

/// Local-first kanban board for AI coding agents.
#[derive(Debug, Parser)]
#[command(name = "kanbot", version, about)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the board: web UI, REST API, live updates, /mcp and the autopilot.
    Serve {
        /// Address to listen on (default: KANBAN_HOST, else 127.0.0.1).
        #[arg(long)]
        host: Option<String>,
        /// Port to listen on (default: KANBAN_PORT, else 7777).
        #[arg(long)]
        port: Option<u16>,
    },
    /// Run the MCP server on stdio (for Claude Code and other MCP clients).
    Mcp,
    /// Review a card's pull request and merge it when clean (started by the board).
    Review {
        /// Card id, e.g. T-012.
        card: String,
        /// Who asked: a human click, or Auto-merge.
        mode: ReviewMode,
    },
    /// Point a project's MCP config and CLAUDE.md at this board.
    ///
    /// One directory is written at once (`--dry-run` to preview). `--all` and
    /// `--user-config` only show what they would change until `--apply`.
    Connect {
        /// Project directory to connect.
        dir: Option<PathBuf>,
        /// Board project id.
        #[arg(long)]
        project: Option<String>,
        /// Reconnect every board project that has a path.
        #[arg(long)]
        all: bool,
        /// Also rewrite the agent-kanban entry of ~/.claude.json.
        #[arg(long)]
        user_config: bool,
        /// Write the changes of --all and --user-config (without it, only show them).
        #[arg(long)]
        apply: bool,
        /// Name of the server in .mcp.json (default: the existing kanban entry, else
        /// agent-kanban).
        #[arg(long)]
        alias: Option<String>,
        /// Name written to history (default: keep the existing one, else claude).
        #[arg(long)]
        actor: Option<String>,
        /// SQLite file (default: KANBAN_DB, else <data dir>/tasks.db).
        #[arg(long, value_name = "PATH")]
        db: Option<PathBuf>,
        /// Leave CLAUDE.md alone.
        #[arg(long)]
        no_claude_md: bool,
        /// Show what would be written, write nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Read-only health report of the database.
    Doctor {
        /// SQLite file (default: KANBAN_DB, else <data dir>/tasks.db).
        #[arg(long, value_name = "PATH")]
        db: Option<PathBuf>,
    },
    /// Reclaim database space (stop the server first).
    Vacuum {
        /// SQLite file (default: KANBAN_DB, else <data dir>/tasks.db).
        #[arg(long, value_name = "PATH")]
        db: Option<PathBuf>,
    },
    /// Install, remove or inspect the background service (launchd or systemd).
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ReviewMode {
    Button,
    Auto,
}

#[derive(Debug, Subcommand)]
pub enum ServiceAction {
    /// Install and start the service.
    Install {
        /// Environment for the service, KEY=VALUE (repeatable).
        #[arg(long = "env", value_name = "KEY=VALUE")]
        env: Vec<String>,
    },
    /// Stop and remove the service.
    Uninstall,
    /// Show whether the service is installed and running.
    Status,
}

impl Command {
    /// The subcommand's name as typed on the command line.
    pub fn name(&self) -> &'static str {
        match self {
            Command::Serve { .. } => "serve",
            Command::Mcp => "mcp",
            Command::Review { .. } => "review",
            Command::Connect { .. } => "connect",
            Command::Doctor { .. } => "doctor",
            Command::Vacuum { .. } => "vacuum",
            Command::Service { .. } => "service",
        }
    }
}
