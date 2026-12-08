//! `kanbot review <card> <button|auto>`: set up the run and hand it to [`Run`]
//! (docs/BEHAVIOR.md, A.2.3). Exit codes: 0 handled, 75 try again later (not counted as a
//! run), 1 crash or usage.

use std::path::PathBuf;

use chrono::Utc;

use super::Mode;
use super::board::{Board, HttpBoard};
use super::config::ReviewConfig;
use super::deps::Installer;
use super::flow::{RealClock, Run, Tools};
use crate::autopilot::discover::NO_GH_USER;
use crate::config::Config;
use crate::ext::checkout::ReviewGit;
use crate::ext::claude::{Claude, resolve_bin};
use crate::ext::gh::Gh;
use crate::ext::{Cmd, SystemCmd};

/// `<runs dir>/<card>/review-<UTC yyyymmddThhmmssZ>`.
pub fn run_dir_for(cfg: &ReviewConfig, card: &str) -> PathBuf {
    let stamp = Utc::now().format("%Y%m%dT%H%M%SZ");
    cfg.runs_dir.join(card).join(format!("review-{stamp}"))
}

/// Run one review to the end with the given tools; the exit code.
pub fn run_with(
    cfg: &ReviewConfig,
    cmd: &dyn Cmd,
    board: &dyn Board,
    card: &str,
    mode: Mode,
) -> i32 {
    let start_failed = |why: &str| {
        board.comment(card, &format!("review: could not start: {why}"));
        1
    };
    if cfg.gh_user.is_none() {
        return start_failed(NO_GH_USER);
    }
    let gh = Gh::new(cmd, cfg.path_appended(), cfg.gh_user.clone());
    let token = match gh.review_token() {
        Ok(t) => t,
        Err(e) => return start_failed(&e),
    };
    let run_dir = run_dir_for(cfg, card);
    if let Err(e) = std::fs::create_dir_all(&run_dir) {
        return start_failed(&format!("cannot create {}: {e}", run_dir.display()));
    }
    let git = ReviewGit::new(cmd, &run_dir, cfg.git_env(Some(&token)));
    let bin = resolve_bin(
        cmd,
        &cfg.path_prefixed(),
        cfg.claude_bin.as_deref(),
        cfg.home.as_deref(),
    );
    let claude = Claude::new(cmd, bin, cfg.claude_env(&token), cfg.review_model.clone());
    let clock = RealClock::new();
    let installer = Installer::default();
    let tools = Tools {
        board,
        gh: &gh,
        git: &git,
        claude: &claude,
        clock: &clock,
        installer: &installer,
    };
    Run::new(tools, cfg, card, mode, &run_dir).run()
}

/// The `kanbot review` subcommand.
pub fn run(card: &str, mode: Mode) -> i32 {
    let data_dir = match Config::from_env() {
        Ok(c) => c.data_dir,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let cfg = ReviewConfig::from_env(&data_dir);
    let board = HttpBoard::new(&cfg.board_url);
    run_with(&cfg, &SystemCmd, &board, card, mode)
}
