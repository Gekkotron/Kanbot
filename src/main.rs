mod cli;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use serde::Serialize;

use cli::{Cli, Command, ServiceAction};
use kanbot::config::{Config, env_var, expand_home};
use kanbot::maintenance;
use kanbot::mcp::connect::ConnectEnv;
use kanbot::mcp::connect_all::{self, RunOptions};
use kanbot::review::Mode;
use kanbot::serve::listen_addr;

fn main() -> ExitCode {
    run(Cli::parse())
}

/// Dispatch a parsed command line.
fn run(cli: Cli) -> ExitCode {
    match cli.command {
        Command::Doctor { db } => with_db(db, |path| maintenance::doctor(path, home().as_deref())),
        Command::Vacuum {
            db,
            prune_archived_days,
        } => with_db(db, |path| {
            maintenance::vacuum_with(path, prune_archived_days, chrono::Utc::now())
        }),
        Command::Serve { host, port } => serve(host, port),
        Command::Mcp => mcp(),
        Command::Review { card, mode } => {
            let mode = match mode {
                cli::ReviewMode::Button => Mode::Button,
                cli::ReviewMode::Auto => Mode::Auto,
                cli::ReviewMode::Review => Mode::ReviewOnly,
                cli::ReviewMode::Fix => Mode::Fix,
            };
            kanbot::logging::init_review(&card);
            // The exit code is the contract with the queue: 75 is not counted as a run.
            let code = kanbot::review::cli::run(&card, mode);
            ExitCode::from(u8::try_from(code).unwrap_or(1))
        }
        Command::Connect {
            dir,
            project,
            all,
            user_config,
            apply,
            alias,
            actor,
            db,
            no_claude_md,
            dry_run,
        } => connect(
            RunOptions {
                dir,
                project,
                all,
                user_config,
                apply,
                alias,
                actor,
                no_claude_md,
                dry_run,
            },
            db,
        ),
        Command::Service { action } => service(action),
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

/// Start the board on a multi-threaded runtime.
fn serve(host: Option<String>, port: Option<u16>) -> ExitCode {
    kanbot::logging::init_service();
    let addr = match listen_addr(host.as_deref(), port, env_var) {
        Ok(a) => a,
        Err(e) => return fail(e),
    };
    let config = match Config::from_env() {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    match runtime.block_on(kanbot::serve::run(config, addr)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(e),
    }
}

/// `kanbot connect`: print the result, and the hints on stderr.
fn connect(opts: RunOptions, db: Option<PathBuf>) -> ExitCode {
    let env = ConnectEnv::from_process();
    let db = match db {
        Some(p) => expand_home(&p.to_string_lossy(), env.home.as_deref()),
        None => match Config::from_env() {
            Ok(c) => c.db_path,
            Err(e) => return fail(e),
        },
    };
    let out = connect_all::run(&opts, &db, &env);
    print!("{}", out.stdout);
    eprint!("{}", out.stderr);
    ExitCode::from(out.code)
}

/// Serve the tools on stdio. One thread is enough for a process that waits on a pipe.
fn mcp() -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    match runtime.block_on(kanbot::mcp::stdio::run()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(e),
    }
}

/// `kanbot service install|uninstall|status`.
fn service(action: ServiceAction) -> ExitCode {
    use kanbot::ext::SystemCmd;
    use kanbot::service;
    let ctx = match service::ServiceCtx::from_process() {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let result = match action {
        ServiceAction::Install { env } => service::install(&ctx, &env, &SystemCmd),
        ServiceAction::Uninstall => service::uninstall(&ctx, &SystemCmd),
        ServiceAction::Status => service::status(&ctx, &SystemCmd).map(|s| s.describe()),
    };
    match result {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(e) => fail(e),
    }
}

/// Report `e` on stderr: as a log line once `serve` or `review` installed the logger.
fn fail(e: impl std::fmt::Display) -> ExitCode {
    if tracing::dispatcher::has_been_set() {
        tracing::error!("{e}");
    } else {
        eprintln!("{e}");
    }
    ExitCode::FAILURE
}

fn home() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf())
}
