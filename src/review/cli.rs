//! `kanbot review <card> <button|auto>`: set up the run and hand it to [`Run`]
//! (docs/BEHAVIOR.md, A.2.3). Exit codes: 0 handled, 75 try again later (not counted as a
//! run), 1 crash or usage.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;

use super::board::{Board, HttpBoard};
use super::config::ReviewConfig;
use super::deps::Installer;
use super::flow::{Clock, RealClock, Run, Tools};
use super::{FIX_BRIEF_FILE, Mode, pending_brief_path};
use crate::autopilot::discover::NO_GH_USER;
use crate::config::Config;
use crate::domain::provider::Provider;
use crate::ext::agent::Agent;
use crate::ext::chat_api::ChatApi;
use crate::ext::checkout::ReviewGit;
use crate::ext::claude::{Claude, resolve_bin};
use crate::ext::cmd::CmdSpec;
use crate::ext::codex::Codex;
use crate::ext::gemini::Gemini;
use crate::ext::gh::Gh;
use crate::ext::gh_net::NET_RETRY_PAUSES;
use crate::ext::no_secrets::NoSecrets;
use crate::ext::remote_tools::RemoteTools;
use crate::ext::{Cmd, SystemCmd};

/// `<runs dir>/<card>/review-<UTC yyyymmddThhmmssZ>`.
pub fn run_dir_for(cfg: &ReviewConfig, card: &str) -> PathBuf {
    let stamp = Utc::now().format("%Y%m%dT%H%M%SZ");
    cfg.runs_dir.join(card).join(format!("review-{stamp}"))
}

/// The brief the board left for a `fix` run, moved into the run dir (where the run's other
/// files live) so a later run never picks it up again. `None` when there is none.
pub fn take_brief(cfg: &ReviewConfig, card: &str, run_dir: &std::path::Path) -> Option<String> {
    let pending = pending_brief_path(&cfg.runs_dir, card);
    let brief = std::fs::read_to_string(&pending).ok()?;
    let kept = run_dir.join(FIX_BRIEF_FILE);
    if std::fs::rename(&pending, &kept).is_err() {
        let _ = std::fs::remove_file(&pending);
    }
    Some(brief)
}

/// `$<NAME>_BIN`, else `which <name>` on `path`; `None` when there is none.
fn find_bin(cmd: &dyn Cmd, path: &str, name: &str, set: Option<&str>) -> Option<PathBuf> {
    if let Some(b) = set.filter(|b| !b.is_empty()) {
        return Some(PathBuf::from(b));
    }
    let which = CmdSpec::new("which")
        .arg(name)
        .env("PATH", path)
        .timeout(Duration::from_secs(10));
    let out = cmd.run(&which).ok().filter(|o| o.success())?;
    let found = out.stdout.trim();
    (!found.is_empty()).then(|| PathBuf::from(found))
}

/// The agent for `p`: Claude gets the GitHub token, the others never do.
fn build_agent<'a>(
    p: Provider,
    model: Option<String>,
    cfg: &ReviewConfig,
    cmd: &'a dyn Cmd,
    clock: &'a dyn Clock,
    token: &str,
) -> Box<dyn Agent + 'a> {
    let path = cfg.path_prefixed();
    match p {
        Provider::Claude => {
            let bin = resolve_bin(cmd, &path, cfg.claude_bin.as_deref(), cfg.home.as_deref());
            Box::new(Claude::new(cmd, bin, cfg.claude_env(token), model))
        }
        Provider::Codex => {
            let bin = find_bin(cmd, &path, "codex", cfg.codex_bin.as_deref());
            Box::new(Codex::new(cmd, bin, cfg.agent_env(), model))
        }
        Provider::Gemini => {
            let bin = find_bin(cmd, &path, "gemini", cfg.gemini_bin.as_deref());
            Box::new(Gemini::new(cmd, bin, cfg.agent_env(), model))
        }
        Provider::Groq | Provider::Nvidia => {
            let key = if p == Provider::Groq {
                cfg.groq_key.as_ref().map(|k| k.expose().to_string())
            } else {
                cfg.nvidia_key.as_ref().map(|k| k.expose().to_string())
            };
            Box::new(ChatApi::new(cmd, p, key, model.unwrap_or_default(), clock))
        }
    }
}

/// Run one review to the end with the given tools; the exit code.
pub fn run_with(
    cfg: &ReviewConfig,
    cmd: &dyn Cmd,
    board: &dyn Board,
    card: &str,
    mode: Mode,
) -> i32 {
    let run_dir = run_dir_for(cfg, card);
    run_in(cfg, cmd, board, card, mode, &run_dir, &RealClock::new())
}

/// [`run_with`] in `run_dir` with `clock`. Every child runs through [`NoSecrets`]: none
/// inherits the GitHub token or a chat API key (docs/BEHAVIOR.md, A.2.11).
pub(super) fn run_in(
    cfg: &ReviewConfig,
    cmd: &dyn Cmd,
    board: &dyn Board,
    card: &str,
    mode: Mode,
    run_dir: &Path,
    clock: &dyn Clock,
) -> i32 {
    let cmd = &NoSecrets(cmd);
    let start_failed = |why: &str| {
        tracing::warn!("review: could not start: {why}");
        board.comment(card, &format!("review: could not start: {why}"));
        1
    };
    if cfg.gh_user.is_none() {
        return start_failed(NO_GH_USER);
    }
    let gh = Gh::new(cmd, cfg.path_appended(), cfg.gh_user.clone())
        .with_net_pauses(NET_RETRY_PAUSES.to_vec());
    let token = match gh.review_token() {
        Ok(t) => t,
        Err(e) => return start_failed(&e),
    };
    if let Err(e) = std::fs::create_dir_all(run_dir) {
        return start_failed(&format!("cannot create {}: {e}", run_dir.display()));
    }
    let brief = (mode == Mode::Fix)
        .then(|| take_brief(cfg, card, run_dir))
        .flatten();
    // Fetch and push authenticate as `KANBAN_GH_USER`; the install and local git do not.
    // They pin the user's own SSH command and password prompt, never the repo's.
    let remote_tools = RemoteTools::resolve(cmd, |k| std::env::var(k).ok());
    let git = ReviewGit::new(cmd, run_dir, cfg.git_env())
        .with_token(&token)
        .with_remote_tools(remote_tools);
    let reviewer_model = cfg.model_for(cfg.reviewer, cfg.reviewer_model_env.as_deref());
    let fixer_model = cfg.model_for(cfg.fixer, cfg.fixer_model_env.as_deref());
    let same = cfg.reviewer == cfg.fixer && reviewer_model == fixer_model;
    let reviewer = build_agent(cfg.reviewer, reviewer_model, cfg, cmd, clock, &token);
    let fixer_own = (!same).then(|| build_agent(cfg.fixer, fixer_model, cfg, cmd, clock, &token));
    let fixer: &dyn Agent = fixer_own.as_deref().unwrap_or(&*reviewer);
    let installer = Installer::default();
    let tools = Tools {
        board,
        gh: &gh,
        git: &git,
        reviewer: &*reviewer,
        fixer,
        clock,
        installer: &installer,
    };
    Run::new(tools, cfg, card, mode, run_dir)
        .with_brief(brief)
        .run()
}

/// The `kanbot review` subcommand.
pub fn run(card: &str, mode: Mode) -> i32 {
    let data_dir = match Config::from_env() {
        Ok(c) => c.data_dir,
        Err(e) => {
            tracing::error!("review: {e}");
            return 1;
        }
    };
    let cfg = ReviewConfig::from_env(&data_dir);
    let board = HttpBoard::new(&cfg.board_url);
    run_with(&cfg, &SystemCmd, &board, card, mode)
}

#[cfg(test)]
#[path = "secrets_tests.rs"]
mod secrets_tests;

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
    fn a_fix_run_takes_the_pending_brief_into_its_run_dir() {
        let h = Harness::new();
        let mut c = card("in_progress");
        c["archived_at"] = serde_json::json!("2026-12-01T00:00:00");
        h.set_card(c);
        let pending = pending_brief_path(&h.cfg.runs_dir, "T-001");
        std::fs::create_dir_all(pending.parent().unwrap()).unwrap();
        std::fs::write(&pending, "Rename foo").unwrap();
        assert_eq!(run_with(&h.cfg, &*h.fake, &h.board, "T-001", Mode::Fix), 0);
        assert_eq!(h.comments(), ["review: card is archived, nothing to do"]);
        assert!(!pending.exists(), "a later run must not reuse it");
        let run = std::fs::read_dir(h.cfg.runs_dir.join("T-001"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.is_dir())
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(run.join(FIX_BRIEF_FILE)).unwrap(),
            "Rename foo"
        );
    }

    #[test]
    fn a_fix_run_without_a_pending_brief_does_nothing() {
        let h = Harness::new();
        assert_eq!(run_with(&h.cfg, &*h.fake, &h.board, "T-001", Mode::Fix), 0);
        assert_eq!(h.comments(), ["review: no fix brief, nothing to do"]);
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
