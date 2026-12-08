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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::cmd::CmdOutput;
    use crate::review::testutil::{Harness, card};

    #[test]
    fn without_a_github_user_it_comments_and_runs_nothing() {
        let mut h = Harness::new();
        h.cfg.gh_user = None;
        assert_eq!(run_with(&h.cfg, &*h.fake, &h.board, "T-001", Mode::Auto), 1);
        assert_eq!(
            h.comments(),
            [
                "review: could not start: set KANBAN_GH_USER to the GitHub account the workers push as"
            ]
        );
        assert!(h.calls().is_empty());
    }

    #[test]
    fn a_missing_gh_token_is_a_failed_start() {
        let h = Harness::new();
        // Replace the harness's token with a refusal.
        let fake = crate::ext::FakeCmd::new();
        fake.on("gh auth token -u bot", CmdOutput::fail(1, "not logged in"));
        assert_eq!(run_with(&h.cfg, &fake, &h.board, "T-001", Mode::Button), 1);
        assert_eq!(
            h.comments(),
            ["review: could not start: no gh token for bot: not logged in"]
        );
        assert_eq!(fake.calls(), ["gh auth token -u bot"]);
    }

    #[test]
    fn a_run_gets_its_own_dir_and_reports_the_exit_code() {
        let h = Harness::new();
        h.set_card(card("done"));
        assert_eq!(
            run_with(&h.cfg, &*h.fake, &h.board, "T-001", Mode::Button),
            0
        );
        assert_eq!(h.comments(), ["review: card is done, not Testing"]);
        let runs = h.cfg.runs_dir.join("T-001");
        let dirs: Vec<_> = std::fs::read_dir(runs).unwrap().collect();
        assert_eq!(dirs.len(), 1);
        let name = dirs[0]
            .as_ref()
            .unwrap()
            .file_name()
            .to_string_lossy()
            .into_owned();
        assert!(name.starts_with("review-") && name.ends_with('Z'), "{name}");
        assert_eq!(name.len(), "review-20261208T101112Z".len());
    }
}
