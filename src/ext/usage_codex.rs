//! The Codex (ChatGPT plan) usage source (docs/BEHAVIOR.md, A.1.6): Codex's own login token
//! from `auth.json` is sent to the ChatGPT usage endpoint with `curl`. Kanbot never refreshes
//! the token, and the token never reaches an argv (the headers go through a 0600 file that is
//! deleted afterwards), an error text or a log line. With a ChatGPT login but no network, the
//! last rate limits Codex wrote to its newest session file stand in.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use super::cmd::Cmd;
use super::usage::{CurlFail, UsageSource, curl_classified, read_small};
use crate::domain::usage::Reading;
use crate::domain::usage_parse::{parse_codex, parse_codex_rollout};

/// The usage endpoint.
pub const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
/// Rollout files read before giving up on the offline fallback.
const ROLLOUT_TRIES: usize = 5;
/// Only this many bytes at the end of a rollout file are read.
const ROLLOUT_TAIL: u64 = 256 * 1024;

/// The real source: Codex's login token plus `curl`.
pub struct CodexUsage {
    pub cmd: Arc<dyn Cmd>,
    /// `$CODEX_HOME/auth.json` or `~/.codex/auth.json`.
    pub auth_file: Option<PathBuf>,
    /// `$CODEX_HOME/sessions` or `~/.codex/sessions`, for the offline fallback.
    pub sessions_dir: Option<PathBuf>,
    /// Directory for the short-lived header file.
    pub scratch: PathBuf,
}

impl CodexUsage {
    /// Settings read from this process: `$CODEX_HOME`, else `~/.codex`.
    pub fn from_process(cmd: Arc<dyn Cmd>, scratch: PathBuf) -> Self {
        let home = crate::config::env_var("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join(".codex")));
        CodexUsage {
            cmd,
            auth_file: home.as_ref().map(|h| h.join("auth.json")),
            sessions_dir: home.map(|h| h.join("sessions")),
            scratch,
        }
    }

    /// The ChatGPT access token and account id, or why there is none.
    fn login(&self) -> Result<(String, Option<String>), String> {
        let none = || "no Codex login found: log in with codex".to_string();
        let text = self
            .auth_file
            .as_ref()
            .and_then(|f| read_small(f))
            .ok_or_else(none)?;
        let v: Value = serde_json::from_str(text.trim()).map_err(|_| none())?;
        let text_of = |p: &str| {
            v.pointer(p)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let api_key = "Codex uses an API key: no plan usage to read";
        if text_of("/auth_mode") == Some("apikey") {
            return Err(api_key.into());
        }
        match text_of("/tokens/access_token") {
            Some(t) => Ok((
                t.to_string(),
                text_of("/tokens/account_id").map(String::from),
            )),
            None if text_of("/OPENAI_API_KEY").is_some() => Err(api_key.into()),
            None => Err(none()),
        }
    }
}

impl UsageSource for CodexUsage {
    fn fetch(&self) -> Result<String, String> {
        let (token, account) = self.login()?;
        let bearer = format!("Bearer {token}");
        let mut headers = vec![("Authorization", bearer.as_str())];
        if let Some(a) = account.as_deref() {
            headers.push(("chatgpt-account-id", a));
        }
        headers.push(("User-Agent", "codex_cli_rs"));
        match curl_classified(
            &*self.cmd,
            &self.scratch,
            CODEX_USAGE_URL,
            "GET",
            &headers,
            None,
        ) {
            Ok(body) => Ok(body),
            Err(CurlFail { network: true, msg }) => {
                // The body handed back is the rollout line itself: `parse` (parse_codex)
                // reads that shape as well as the endpoint's.
                self.sessions_dir
                    .as_deref()
                    .and_then(last_rollout_line)
                    .ok_or(msg)
            }
            Err(e) => Err(e.msg),
        }
    }

    fn parse(&self, body: &str) -> Result<Reading, String> {
        parse_codex(body)
    }
}

/// The last line with rate limits of the newest rollout file (`YYYY/MM/DD/rollout-*.jsonl`,
/// newest by path) that has one.
fn last_rollout_line(sessions: &Path) -> Option<String> {
    let mut files = Vec::new();
    collect(sessions, 0, &mut files);
    files.sort();
    files.iter().rev().take(ROLLOUT_TRIES).find_map(|f| {
        let text = read_tail(f)?;
        text.lines()
            .rev()
            .find(|l| parse_codex_rollout(l).is_some())
            .map(str::to_string)
    })
}

/// The last [`ROLLOUT_TAIL`] bytes of `path` as lines, without the first (possibly cut) one.
fn read_tail(path: &Path) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(ROLLOUT_TAIL);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    f.take(ROLLOUT_TAIL).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    if start == 0 {
        return Some(text);
    }
    text.split_once('\n').map(|(_, rest)| rest.to_string())
}

/// Rollout files under `dir`, which is year, month and day directories deep.
fn collect(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if depth < 3 && p.is_dir() {
            collect(&p, depth + 1, out);
        } else if depth == 3
            && p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(".jsonl"))
        {
            out.push(p);
        }
    }
}

#[cfg(test)]
#[path = "usage_codex_tests.rs"]
mod tests;
