//! The Claude subscription usage source (docs/BEHAVIOR.md, A.1.6): Claude Code's own
//! login token, read from the macOS keychain or its credentials file, is sent to the
//! usage endpoint with `curl`. Kanbot never refreshes the token, and the token never
//! reaches an argv (the headers go through a 0600 file that is deleted afterwards), an
//! error text or a log line.

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::cmd::{Cmd, CmdSpec};
use crate::domain::usage::Reading;

/// The usage endpoint.
pub const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
/// The keychain item Claude Code stores its login in.
pub const KEYCHAIN_SERVICE: &str = "Claude Code-credentials";
/// Each external command (`security`, `curl`) gets this long.
pub const STEP_TIMEOUT: Duration = Duration::from_secs(20);
/// Most characters of a curl error echoed back.
const ERR_MAX: usize = 200;
/// Most bytes read from a small JSON login or settings file.
pub(crate) const JSON_MAX: u64 = 64 * 1024;

/// A small text file, or `None` when it is missing, unreadable, not UTF-8 or over
/// [`JSON_MAX`] bytes (treated as malformed).
pub(crate) fn read_small(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(JSON_MAX + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= JSON_MAX).then_some(text)
}

/// Makes each header file name unique within the process.
static HEADER_SEQ: AtomicUsize = AtomicUsize::new(0);

/// Where the raw usage JSON comes from.
pub trait UsageSource: Send + Sync {
    /// The raw JSON body of a 200 answer.
    fn fetch(&self) -> Result<String, String>;

    /// The worker model whose quota is read, when the quota is per model (Gemini); `None`
    /// for the CLI's default. Nothing for the other sources.
    fn set_model(&self, _model: Option<&str>) {}

    /// Read the usage windows out of what [`fetch`](Self::fetch) returned. Claude's answer
    /// by default; the Codex and Gemini sources parse their own shapes.
    fn parse(&self, body: &str) -> Result<Reading, String> {
        crate::domain::usage::parse(body)
    }
}

/// The real source: Claude Code's login token plus `curl`.
pub struct ClaudeUsage {
    pub cmd: Arc<dyn Cmd>,
    /// Try the macOS keychain first.
    pub keychain: bool,
    /// The account name of the keychain item.
    pub user: Option<String>,
    /// The credentials file, tried when the keychain gives nothing.
    pub creds_file: Option<PathBuf>,
    /// Directory for the short-lived header file.
    pub scratch: PathBuf,
    /// The clock, in milliseconds since the epoch.
    pub now_ms: fn() -> i64,
}

fn system_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl ClaudeUsage {
    /// Settings read from this process: macOS keychain, `$USER`, and
    /// `$CLAUDE_CONFIG_DIR/.credentials.json` or `~/.claude/.credentials.json`.
    pub fn from_process(cmd: Arc<dyn Cmd>, scratch: PathBuf) -> Self {
        let creds_file = crate::config::env_var("CLAUDE_CONFIG_DIR")
            .map(|d| PathBuf::from(d).join(".credentials.json"))
            .or_else(|| {
                directories::BaseDirs::new()
                    .map(|b| b.home_dir().join(".claude").join(".credentials.json"))
            });
        ClaudeUsage {
            cmd,
            keychain: cfg!(target_os = "macos"),
            user: crate::config::env_var("USER"),
            creds_file,
            scratch,
            now_ms: system_now_ms,
        }
    }

    /// The login token, or why there is none.
    fn token(&self) -> Result<String, String> {
        let mut found = None;
        if self.keychain
            && let Some(user) = &self.user
        {
            let spec = CmdSpec::new("security")
                .args(["find-generic-password", "-s", KEYCHAIN_SERVICE, "-a"])
                .arg(user)
                .arg("-w")
                .timeout(STEP_TIMEOUT);
            if let Ok(out) = self.cmd.run(&spec)
                && out.success()
            {
                found = parse_login(&out.stdout);
            }
        }
        if found.is_none()
            && let Some(file) = &self.creds_file
            && let Ok(text) = std::fs::read_to_string(file)
        {
            found = parse_login(&text);
        }
        let (token, expires_at) = found.ok_or("no Claude login found: log in with claude")?;
        if expires_at.is_some_and(|e| e <= (self.now_ms)()) {
            return Err(
                "the Claude login has expired; it renews the next time Claude Code runs".into(),
            );
        }
        Ok(token)
    }
}

impl UsageSource for ClaudeUsage {
    fn fetch(&self) -> Result<String, String> {
        let token = self.token()?;
        curl_with_headers(
            &*self.cmd,
            &self.scratch,
            USAGE_URL,
            "GET",
            &[
                ("Authorization", &format!("Bearer {token}")),
                ("anthropic-beta", "oauth-2025-04-20"),
            ],
            None,
        )
    }
}

/// Why a [`curl_classified`] call failed.
#[derive(Debug)]
pub(crate) struct CurlFail {
    /// The request never got an answer: DNS, connect, TLS, timeout (curl exit 6, 7, 28, 35,
    /// 52 or 56, or Kanbot's own timeout), as opposed to an answer that will not change.
    pub network: bool,
    /// `usage request failed: ...`, with the token blanked.
    pub msg: String,
}

/// Run one request with `curl`. The headers (and so the token) go through a 0600 file in
/// `scratch` that is deleted afterwards, never through argv; `body` (no secret) goes with
/// `--data`. Returns the body of a 200 answer.
pub(crate) fn curl_with_headers(
    cmd: &dyn Cmd,
    scratch: &Path,
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Result<String, String> {
    curl_classified(cmd, scratch, url, method, headers, body).map_err(|e| e.msg)
}

/// [`curl_with_headers`] that also says whether the failure was a network one.
pub(crate) fn curl_classified(
    cmd: &dyn Cmd,
    scratch: &Path,
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Result<String, CurlFail> {
    let other = |msg: String| CurlFail {
        network: false,
        msg,
    };
    std::fs::create_dir_all(scratch)
        .map_err(|e| other(format!("usage request failed: {}", e.kind())))?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = HEADER_SEQ.fetch_add(1, Ordering::Relaxed);
    let file = scratch.join(format!(".usage-hdr-{}-{nanos}-{seq}", std::process::id()));
    let wrote = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&file)
        .and_then(|mut f| {
            headers
                .iter()
                .try_for_each(|(k, v)| writeln!(f, "{k}: {v}"))
        });
    let result = match wrote {
        Ok(()) => run_curl(cmd, &file, url, method, headers, body),
        Err(e) => Err(other(format!("usage request failed: {}", e.kind()))),
    };
    let _ = std::fs::remove_file(&file);
    result
}

/// Curl exit codes that mean the network failed: could not resolve, could not connect,
/// timed out, TLS connect error, empty reply, receive error.
const NETWORK_EXITS: [i32; 6] = [6, 7, 28, 35, 52, 56];

fn run_curl(
    cmd: &dyn Cmd,
    header_file: &Path,
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Result<String, CurlFail> {
    // The secrets to blank out of anything echoed back: header values, without the scheme.
    let secrets: Vec<&str> = headers
        .iter()
        .map(|(_, v)| v.strip_prefix("Bearer ").unwrap_or(v))
        .filter(|v| v.len() >= 8)
        .collect();
    let mask = |t: &str| {
        secrets
            .iter()
            .fold(t.to_string(), |t, s| t.replace(s, "[redacted]"))
    };
    let mut spec = CmdSpec::new("curl")
        .args(["-sS", "--max-time", "15", "-H"])
        .arg(format!("@{}", header_file.display()));
    if method != "GET" {
        spec = spec.args(["-X", method]);
    }
    if let Some(body) = body {
        spec = spec.args(["--data", body]);
    }
    let spec = spec
        .args(["-w", "\n%{http_code}", url])
        .timeout(STEP_TIMEOUT);
    let fail = |network: bool, text: &str| CurlFail {
        network,
        msg: failure(&mask(text)),
    };
    let out = cmd.run(&spec).map_err(|e| fail(false, &e.to_string()))?;
    if out.timed_out {
        return Err(CurlFail {
            network: true,
            msg: "usage request failed: timed out".into(),
        });
    }
    if !out.success() {
        let network = out.code.is_some_and(|c| NETWORK_EXITS.contains(&c));
        return Err(fail(network, out.stderr.lines().next().unwrap_or("")));
    }
    let (body, code) = out.stdout.trim_end().rsplit_once('\n').unwrap_or(("", ""));
    if code.trim() == "200" {
        return Ok(body.to_string());
    }
    let mut msg = format!("usage request failed: HTTP {}", code.trim());
    if let Ok(v) = serde_json::from_str::<Value>(body)
        && let Some(m) = v.pointer("/error/message").and_then(Value::as_str)
    {
        msg.push_str(": ");
        msg.push_str(&mask(m));
    }
    Err(CurlFail {
        network: false,
        msg,
    })
}

/// `usage request failed: <text>`, cut short (the caller blanks the secrets first).
fn failure(text: &str) -> String {
    let text: String = text.trim().chars().take(ERR_MAX).collect();
    format!("usage request failed: {text}")
}

/// `claudeAiOauth.accessToken` and `expiresAt` (ms) from the login JSON.
fn parse_login(text: &str) -> Option<(String, Option<i64>)> {
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    let oauth = v.get("claudeAiOauth")?;
    let token = oauth.get("accessToken")?.as_str()?.trim();
    if token.is_empty() {
        return None;
    }
    let expires = oauth.get("expiresAt").and_then(Value::as_i64);
    Some((token.to_string(), expires))
}

/// A scripted [`UsageSource`] for tests.
pub struct FakeUsage {
    reply: Mutex<Result<String, String>>,
    calls: AtomicUsize,
    /// Parse the answer as Gemini's quota answer instead of Claude's.
    gemini: AtomicBool,
}

impl FakeUsage {
    /// Answers every fetch with `r`.
    pub fn new(r: Result<String, String>) -> Self {
        FakeUsage {
            reply: Mutex::new(r),
            calls: AtomicUsize::new(0),
            gemini: AtomicBool::new(false),
        }
    }

    /// From now on, read the answer as Gemini's quota answer (its day window).
    pub fn parse_as_gemini(&self) {
        self.gemini.store(true, Ordering::SeqCst);
    }

    /// Change the answer.
    pub fn set(&self, r: Result<String, String>) {
        *self.reply.lock().unwrap_or_else(|e| e.into_inner()) = r;
    }

    /// How many fetches ran.
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl UsageSource for FakeUsage {
    fn fetch(&self) -> Result<String, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.reply.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn parse(&self, body: &str) -> Result<Reading, String> {
        if self.gemini.load(Ordering::SeqCst) {
            crate::domain::usage_parse::parse_gemini_quota(body, None)
        } else {
            crate::domain::usage::parse(body)
        }
    }
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
