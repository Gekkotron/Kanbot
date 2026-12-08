mod cli;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use serde::Serialize;

use cli::{Cli, Command};
use kanbot::config::{Config, expand_home};
use kanbot::maintenance;

fn main() -> ExitCode {
    run(Cli::parse())
}

/// Dispatch a parsed command line. Subcommands not built yet exit with code 2, so no
/// script mistakes them for success.
fn run(cli: Cli) -> ExitCode {
    match cli.command {
        Command::Doctor { db } => with_db(db, |path| maintenance::doctor(path, home().as_deref())),
        Command::Vacuum { db } => with_db(db, maintenance::vacuum),
        other => {
            eprintln!("kanbot {}: not built yet", other.name());
            ExitCode::from(2)
        }
    }
}

/// Resolve the database path, run `f`, print its JSON result (indent 2, non-ASCII kept).
fn with_db<T: Serialize, E: std::fmt::Display>(
    db: Option<PathBuf>,
    f: impl FnOnce(&Path) -> Result<T, E>,
) -> ExitCode {
    let path = match db {
        Some(p) => expand_home(&p.to_string_lossy(), home().as_deref()),
        None => match Config::from_env() {
            Ok(c) => c.db_path,
            Err(e) => return fail(e),
        },
    };
    match f(&path) {
        Ok(out) => match serde_json::to_string_pretty(&out) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        Err(e) => fail(e),
    }
}

fn fail(e: impl std::fmt::Display) -> ExitCode {
    eprintln!("{e}");
    ExitCode::FAILURE
}

fn home() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf())
}
