mod cli;

use std::process::ExitCode;

use clap::Parser;

use cli::Cli;

fn main() -> ExitCode {
    run(Cli::parse())
}

/// Dispatch a parsed command line. Subcommands not built yet exit with code 2, so no
/// script mistakes them for success.
fn run(cli: Cli) -> ExitCode {
    let name = cli.command.name();
    eprintln!("kanbot {name}: not built yet");
    ExitCode::from(2)
}
