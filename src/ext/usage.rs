//! The Claude subscription usage source (docs/BEHAVIOR.md, A.1.6): Claude Code's own
//! login token, read from the macOS keychain or its credentials file, is sent to the
//! usage endpoint with `curl`. Kanbot never refreshes the token, and the token never
//! reaches an argv (the headers go through a 0600 file that is deleted afterwards), an
//! error text or a log line.

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::cmd::{Cmd, CmdSpec};

/// The usage endpoint.
pub const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
/// The keychain item Claude Code stores its login in.
pub const KEYCHAIN_SERVICE: &str = "Claude Code-credentials";
/// Each external command (`security`, `curl`) gets this long.
pub const STEP_TIMEOUT: Duration = Duration::from_secs(20);
/// Most characters of a curl error echoed back.
const ERR_MAX: usize = 200;

/// Where the raw usage JSON comes from.
pub trait UsageSource: Send + Sync {
    /// The raw JSON body of a 200 answer.
    fn fetch(&self) -> Result<String, String>;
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

    fn request(&self, token: &str) -> Result<String, String> {
        std::fs::create_dir_all(&self.scratch)
            .map_err(|e| format!("usage request failed: {}", e.kind()))?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let file = self
            .scratch
            .join(format!(".usage-hdr-{}-{nanos}", std::process::id()));
        let wrote = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file)
            .and_then(|mut f| {
                write!(
                    f,
                    "Authorization: Bearer {token}\nanthropic-beta: oauth-2025-04-20\n"
                )
            });
        let result = match wrote {
            Ok(()) => self.curl(&file, token),
            Err(e) => Err(format!("usage request failed: {}", e.kind())),
        };
        let _ = std::fs::remove_file(&file);
        result
    }

    fn curl(&self, header_file: &std::path::Path, token: &str) -> Result<String, String> {
        let spec = CmdSpec::new("curl")
            .args(["-sS", "--max-time", "15", "-H"])
            .arg(format!("@{}", header_file.display()))
            .args(["-w", "\n%{http_code}", USAGE_URL])
            .timeout(STEP_TIMEOUT);
        let out = self
            .cmd
            .run(&spec)
            .map_err(|e| failure(&e.to_string(), token))?;
        if out.timed_out {
            return Err("usage request failed: timed out".into());
        }
        if !out.success() {
            return Err(failure(out.stderr.lines().next().unwrap_or(""), token));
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
            msg.push_str(&m.replace(token, "[redacted]"));
        }
        Err(msg)
    }
}

impl UsageSource for ClaudeUsage {
    fn fetch(&self) -> Result<String, String> {
        let token = self.token()?;
        self.request(&token)
    }
}

/// `usage request failed: <text>`, cut short and with the token blanked.
fn failure(text: &str, token: &str) -> String {
    let text = text.replace(token, "[redacted]");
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
}

impl FakeUsage {
    /// Answers every fetch with `r`.
    pub fn new(r: Result<String, String>) -> Self {
        FakeUsage {
            reply: Mutex::new(r),
            calls: AtomicUsize::new(0),
        }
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
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
